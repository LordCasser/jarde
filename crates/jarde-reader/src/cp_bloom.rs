//! Compact 256-byte (2048-bit) zero-false-negative Constant-Pool Bloom filter (`CpBloom`).
//!
//! Inspired by Atlas's 256-byte `TokenBloom` pre-filter, tailored to JVM classfiles where the
//! constant pool is a closed table of every symbol, descriptor, signature, annotation, bootstrap
//! handle, and literal a class can reference.
//!
//! Every insertion hashes domain-separated raw JVM bytes with 4 double-hashed bit positions across
//! 2048 bits (`[u64; 32]`). When `may_contain_*` returns `false`, it is mathematically impossible
//! for the classfile to contain a matching reference in any `Code` instruction, exception handler,
//! `Signature`, annotation, `InnerClasses`/`EnclosingMethod`/`Nest*`/`PermittedSubclasses`,
//! `Module`, `ConstantValue`, or `BootstrapMethods` attribute.

use crate::classfile::{CpEntryFacts, CpEntryKind, DescriptorKind, descriptor_types};
use crate::model::SymbolRef;
use serde::{Deserialize, Serialize};

/// Fixed serialized size of one `CpBloom` fingerprint in bytes (2048 bits).
pub const CP_BLOOM_BYTES: usize = 256;
const CP_BLOOM_WORDS: usize = 32;
const CP_BLOOM_BITS_MASK: u64 = 2047;
const CP_BLOOM_HASH_COUNT: u64 = 4;

const DOMAIN_CLASS: u8 = b'C';
const DOMAIN_METHOD_REF: u8 = b'M';
const DOMAIN_FIELD_REF: u8 = b'F';
const DOMAIN_MEMBER_SHAPE: u8 = b'S';
const DOMAIN_OWNER_MEMBER: u8 = b'P';
const DOMAIN_UTF8_EXACT: u8 = b'U';
const DOMAIN_STRING_LIT: u8 = b'T';
const DOMAIN_INT_LIT: u8 = b'I';
const DOMAIN_LONG_LIT: u8 = b'J';
const DOMAIN_FLOAT_LIT: u8 = b'f';
const DOMAIN_DOUBLE_LIT: u8 = b'd';

const CP_TAG_UTF8: u8 = 1;
const CP_TAG_INTEGER: u8 = 3;
const CP_TAG_FLOAT: u8 = 4;
const CP_TAG_LONG: u8 = 5;
const CP_TAG_DOUBLE: u8 = 6;
const CP_TAG_CLASS: u8 = 7;
const CP_TAG_STRING: u8 = 8;
const CP_TAG_FIELD_REF: u8 = 9;
const CP_TAG_METHOD_REF: u8 = 10;
const CP_TAG_INTERFACE_METHOD_REF: u8 = 11;
const CP_TAG_NAME_AND_TYPE: u8 = 12;
const CP_TAG_METHOD_HANDLE: u8 = 15;
const CP_TAG_METHOD_TYPE: u8 = 16;
const CP_TAG_DYNAMIC: u8 = 17;
const CP_TAG_INVOKE_DYNAMIC: u8 = 18;
const CP_TAG_MODULE: u8 = 19;
const CP_TAG_PACKAGE: u8 = 20;

/// Borrowed constant-pool reference event emitted by [`visit_constant_pool_refs`] and
/// [`visit_classfile_cp_refs`].
///
/// Both [`CpBloom`] and exact constant-pool census indexes share this enumerator so descriptor,
/// signature, array-element, and member-reference extraction has a single zero-false-negative
/// owner.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CpRefEvent<'a> {
    /// Raw `CONSTANT_Utf8` entry bytes.
    Utf8(&'a [u8]),
    /// Referenced internal class name from `CONSTANT_Class` (raw and stripped array element),
    /// member-ref owner, or `Utf8`/`MethodType` descriptor and generic signature extraction.
    Class(&'a [u8]),
    /// `CONSTANT_Integer` literal value.
    Integer(i32),
    /// `CONSTANT_Float` literal IEEE-754 bits.
    Float(u32),
    /// `CONSTANT_Long` literal value.
    Long(i64),
    /// `CONSTANT_Double` literal IEEE-754 bits.
    Double(u64),
    /// `CONSTANT_String` literal UTF-8 bytes.
    String(&'a [u8]),
    /// `CONSTANT_Fieldref` `(owner, name, descriptor)`.
    FieldRef {
        owner: &'a [u8],
        name: &'a [u8],
        descriptor: &'a [u8],
    },
    /// `CONSTANT_Methodref` or `CONSTANT_InterfaceMethodref` `(owner, name, descriptor)`.
    MethodRef {
        owner: &'a [u8],
        name: &'a [u8],
        descriptor: &'a [u8],
    },
    /// `CONSTANT_NameAndType` `(name, descriptor)`.
    NameAndType {
        name: &'a [u8],
        descriptor: &'a [u8],
    },
    /// `CONSTANT_Dynamic` `(name, descriptor)` (implicit empty owner `b""`).
    Dynamic {
        name: &'a [u8],
        descriptor: &'a [u8],
    },
    /// `CONSTANT_InvokeDynamic` `(name, descriptor)` (implicit empty owner `b""`).
    InvokeDynamic {
        name: &'a [u8],
        descriptor: &'a [u8],
    },
    /// `CONSTANT_MethodType` raw descriptor bytes (referenced classes are also emitted as `Class`).
    MethodType(&'a [u8]),
}

/// Visits every constant-pool reference event in a parsed constant pool.
pub fn visit_constant_pool_refs(pool: &[CpEntryFacts], mut emit: impl FnMut(CpRefEvent<'_>)) {
    for entry in pool {
        match &entry.kind {
            CpEntryKind::Utf8 { bytes } => {
                emit(CpRefEvent::Utf8(&bytes.0));
                extract_descriptor_and_signature_classes(&bytes.0, |class_name| {
                    emit_class_bytes(class_name, &mut emit);
                });
            }
            CpEntryKind::Integer { value } => emit(CpRefEvent::Integer(*value)),
            CpEntryKind::Float { bits } => emit(CpRefEvent::Float(*bits)),
            CpEntryKind::Long { value } => emit(CpRefEvent::Long(*value)),
            CpEntryKind::Double { bits } => emit(CpRefEvent::Double(*bits)),
            CpEntryKind::Class { name, .. } => emit_class_bytes(&name.0, &mut emit),
            CpEntryKind::String { value, .. } => emit(CpRefEvent::String(&value.0)),
            CpEntryKind::FieldRef {
                owner,
                name,
                descriptor,
                ..
            } => {
                emit_class_bytes(&owner.0, &mut emit);
                emit(CpRefEvent::FieldRef {
                    owner: &owner.0,
                    name: &name.0,
                    descriptor: &descriptor.0,
                });
            }
            CpEntryKind::MethodRef {
                owner,
                name,
                descriptor,
                ..
            }
            | CpEntryKind::InterfaceMethodRef {
                owner,
                name,
                descriptor,
                ..
            } => {
                emit_class_bytes(&owner.0, &mut emit);
                emit(CpRefEvent::MethodRef {
                    owner: &owner.0,
                    name: &name.0,
                    descriptor: &descriptor.0,
                });
            }
            CpEntryKind::NameAndType {
                name, descriptor, ..
            } => emit(CpRefEvent::NameAndType {
                name: &name.0,
                descriptor: &descriptor.0,
            }),
            CpEntryKind::Dynamic {
                name, descriptor, ..
            } => emit(CpRefEvent::Dynamic {
                name: &name.0,
                descriptor: &descriptor.0,
            }),
            CpEntryKind::InvokeDynamic {
                name, descriptor, ..
            } => emit(CpRefEvent::InvokeDynamic {
                name: &name.0,
                descriptor: &descriptor.0,
            }),
            CpEntryKind::MethodType { descriptor, .. } => {
                emit(CpRefEvent::MethodType(&descriptor.0));
                extract_descriptor_and_signature_classes(&descriptor.0, |class_name| {
                    emit_class_bytes(class_name, &mut emit);
                });
            }
            CpEntryKind::MethodHandle { .. }
            | CpEntryKind::Module { .. }
            | CpEntryKind::Package { .. } => {}
        }
    }
}

/// Validates raw JVM classfile constant-pool structure and visits every reference event without
/// materializing intermediate `CpEntryFacts`.
///
/// Returns `None` — without emitting any events — if the classfile header is missing/truncated,
/// contains an unknown constant-pool tag, overflows `constant_pool_count` on a 2-slot
/// `Long`/`Double` entry, or holds any dangling/mistyped constant-pool reference.
pub fn visit_classfile_cp_refs(bytes: &[u8], mut emit: impl FnMut(CpRefEvent<'_>)) -> Option<()> {
    if bytes.len() < 10 || bytes[..4] != 0xCAFE_BABEu32.to_be_bytes() {
        return None;
    }
    let count = u16::from_be_bytes([bytes[8], bytes[9]]);
    if count == 0 {
        return None;
    }
    let mut slots: Vec<Option<(u8, usize, usize)>> = vec![None; usize::from(count)];
    let mut slot = 1u16;
    let mut offset = 10usize;
    while slot < count {
        let tag = *bytes.get(offset)?;
        let payload_start = offset.checked_add(1)?;
        let payload_len = match tag {
            CP_TAG_UTF8 => {
                let str_len = usize::from(read_be_u16(bytes, payload_start)?);
                str_len.checked_add(2)?
            }
            CP_TAG_INTEGER | CP_TAG_FLOAT => 4,
            CP_TAG_LONG | CP_TAG_DOUBLE => 8,
            CP_TAG_CLASS | CP_TAG_STRING | CP_TAG_METHOD_TYPE | CP_TAG_MODULE | CP_TAG_PACKAGE => 2,
            CP_TAG_FIELD_REF
            | CP_TAG_METHOD_REF
            | CP_TAG_INTERFACE_METHOD_REF
            | CP_TAG_NAME_AND_TYPE
            | CP_TAG_DYNAMIC
            | CP_TAG_INVOKE_DYNAMIC => 4,
            CP_TAG_METHOD_HANDLE => 3,
            _ => return None,
        };
        let end = payload_start.checked_add(payload_len)?;
        if end > bytes.len() {
            return None;
        }
        slots[usize::from(slot)] = Some((tag, payload_start, payload_len));
        offset = end;
        let width = if matches!(tag, CP_TAG_LONG | CP_TAG_DOUBLE) {
            2u16
        } else {
            1u16
        };
        slot = slot.checked_add(width)?;
    }
    if slot != count {
        return None;
    }

    // Validate all cross-slot references before emitting any event so malformed classfiles never
    // leave partial observations in caller state.
    for entry in slots.iter().skip(1) {
        let Some((tag, payload_start, payload_len)) = *entry else {
            continue;
        };
        match tag {
            CP_TAG_UTF8 => {
                let _ = bytes.get(payload_start + 2..payload_start + payload_len)?;
            }
            CP_TAG_INTEGER | CP_TAG_FLOAT => {
                let _ = read_be_array::<4>(bytes, payload_start)?;
            }
            CP_TAG_LONG | CP_TAG_DOUBLE => {
                let _ = read_be_array::<8>(bytes, payload_start)?;
            }
            CP_TAG_CLASS | CP_TAG_STRING | CP_TAG_METHOD_TYPE | CP_TAG_MODULE | CP_TAG_PACKAGE => {
                let index = read_be_u16(bytes, payload_start)?;
                let _ = lookup_utf8(bytes, &slots, index)?;
            }
            CP_TAG_FIELD_REF | CP_TAG_METHOD_REF | CP_TAG_INTERFACE_METHOD_REF => {
                let class_index = read_be_u16(bytes, payload_start)?;
                let nat_index = read_be_u16(bytes, payload_start + 2)?;
                let _ = lookup_class_name(bytes, &slots, class_index)?;
                let _ = lookup_name_and_type(bytes, &slots, nat_index)?;
            }
            CP_TAG_NAME_AND_TYPE => {
                let name_index = read_be_u16(bytes, payload_start)?;
                let desc_index = read_be_u16(bytes, payload_start + 2)?;
                let _ = lookup_utf8(bytes, &slots, name_index)?;
                let _ = lookup_utf8(bytes, &slots, desc_index)?;
            }
            CP_TAG_METHOD_HANDLE => {
                let reference_kind = *bytes.get(payload_start)?;
                let reference_index = read_be_u16(bytes, payload_start + 1)?;
                let (target_tag, _, _) = lookup_slot(&slots, reference_index)?;
                let valid_target = match reference_kind {
                    1..=4 => target_tag == CP_TAG_FIELD_REF,
                    5 | 8 => target_tag == CP_TAG_METHOD_REF,
                    6 | 7 => {
                        matches!(target_tag, CP_TAG_METHOD_REF | CP_TAG_INTERFACE_METHOD_REF)
                    }
                    9 => target_tag == CP_TAG_INTERFACE_METHOD_REF,
                    _ => false,
                };
                if !valid_target {
                    return None;
                }
            }
            CP_TAG_DYNAMIC | CP_TAG_INVOKE_DYNAMIC => {
                let nat_index = read_be_u16(bytes, payload_start + 2)?;
                let _ = lookup_name_and_type(bytes, &slots, nat_index)?;
            }
            _ => return None,
        }
    }

    for entry in slots.iter().skip(1) {
        let Some((tag, payload_start, payload_len)) = *entry else {
            continue;
        };
        match tag {
            CP_TAG_UTF8 => {
                let utf8 = bytes.get(payload_start + 2..payload_start + payload_len)?;
                emit(CpRefEvent::Utf8(utf8));
                extract_descriptor_and_signature_classes(utf8, |class_name| {
                    emit_class_bytes(class_name, &mut emit);
                });
            }
            CP_TAG_INTEGER => {
                let value = i32::from_be_bytes(read_be_array(bytes, payload_start)?);
                emit(CpRefEvent::Integer(value));
            }
            CP_TAG_FLOAT => {
                let bits = u32::from_be_bytes(read_be_array(bytes, payload_start)?);
                emit(CpRefEvent::Float(bits));
            }
            CP_TAG_LONG => {
                let value = i64::from_be_bytes(read_be_array(bytes, payload_start)?);
                emit(CpRefEvent::Long(value));
            }
            CP_TAG_DOUBLE => {
                let bits = u64::from_be_bytes(read_be_array(bytes, payload_start)?);
                emit(CpRefEvent::Double(bits));
            }
            CP_TAG_CLASS => {
                let name_index = read_be_u16(bytes, payload_start)?;
                let name = lookup_utf8(bytes, &slots, name_index)?;
                emit_class_bytes(name, &mut emit);
            }
            CP_TAG_STRING => {
                let utf8_index = read_be_u16(bytes, payload_start)?;
                let value = lookup_utf8(bytes, &slots, utf8_index)?;
                emit(CpRefEvent::String(value));
            }
            CP_TAG_FIELD_REF => {
                let class_index = read_be_u16(bytes, payload_start)?;
                let nat_index = read_be_u16(bytes, payload_start + 2)?;
                let owner = lookup_class_name(bytes, &slots, class_index)?;
                let (name, descriptor) = lookup_name_and_type(bytes, &slots, nat_index)?;
                emit_class_bytes(owner, &mut emit);
                emit(CpRefEvent::FieldRef {
                    owner,
                    name,
                    descriptor,
                });
            }
            CP_TAG_METHOD_REF | CP_TAG_INTERFACE_METHOD_REF => {
                let class_index = read_be_u16(bytes, payload_start)?;
                let nat_index = read_be_u16(bytes, payload_start + 2)?;
                let owner = lookup_class_name(bytes, &slots, class_index)?;
                let (name, descriptor) = lookup_name_and_type(bytes, &slots, nat_index)?;
                emit_class_bytes(owner, &mut emit);
                emit(CpRefEvent::MethodRef {
                    owner,
                    name,
                    descriptor,
                });
            }
            CP_TAG_NAME_AND_TYPE => {
                let name_index = read_be_u16(bytes, payload_start)?;
                let desc_index = read_be_u16(bytes, payload_start + 2)?;
                let name = lookup_utf8(bytes, &slots, name_index)?;
                let descriptor = lookup_utf8(bytes, &slots, desc_index)?;
                emit(CpRefEvent::NameAndType { name, descriptor });
            }
            CP_TAG_METHOD_TYPE => {
                let desc_index = read_be_u16(bytes, payload_start)?;
                let descriptor = lookup_utf8(bytes, &slots, desc_index)?;
                emit(CpRefEvent::MethodType(descriptor));
                extract_descriptor_and_signature_classes(descriptor, |class_name| {
                    emit_class_bytes(class_name, &mut emit);
                });
            }
            CP_TAG_DYNAMIC => {
                let nat_index = read_be_u16(bytes, payload_start + 2)?;
                let (name, descriptor) = lookup_name_and_type(bytes, &slots, nat_index)?;
                emit(CpRefEvent::Dynamic { name, descriptor });
            }
            CP_TAG_INVOKE_DYNAMIC => {
                let nat_index = read_be_u16(bytes, payload_start + 2)?;
                let (name, descriptor) = lookup_name_and_type(bytes, &slots, nat_index)?;
                emit(CpRefEvent::InvokeDynamic { name, descriptor });
            }
            CP_TAG_METHOD_HANDLE | CP_TAG_MODULE | CP_TAG_PACKAGE => {}
            _ => return None,
        }
    }
    Some(())
}

/// Emits raw class bytes plus the stripped element class name for array class entries
/// (`[Ljava/lang/String;`, `[[Lpkg/Foo;`).
fn emit_class_bytes<'a>(raw: &'a [u8], emit: &mut impl FnMut(CpRefEvent<'a>)) {
    emit(CpRefEvent::Class(raw));
    if raw.starts_with(b"[") {
        let stripped = raw.iter().position(|&b| b != b'[').map(|i| &raw[i..]);
        if let Some(rest) = stripped
            && rest.starts_with(b"L")
            && rest.ends_with(b";")
            && rest.len() > 2
        {
            emit(CpRefEvent::Class(&rest[1..rest.len() - 1]));
        }
    }
}

/// Fixed-size 256-byte zero-false-negative Bloom fingerprint of a classfile's constant pool.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash, Serialize, Deserialize)]
pub struct CpBloom {
    words: [u64; CP_BLOOM_WORDS],
}

impl CpBloom {
    /// Constructs an empty fingerprint with zero bits set.
    pub const fn new() -> Self {
        Self {
            words: [0u64; CP_BLOOM_WORDS],
        }
    }

    /// Serializes the fingerprint into a deterministic 256-byte little-endian array.
    pub fn to_bytes(&self) -> [u8; CP_BLOOM_BYTES] {
        let mut out = [0u8; CP_BLOOM_BYTES];
        for (idx, word) in self.words.iter().enumerate() {
            out[idx * 8..(idx + 1) * 8].copy_from_slice(&word.to_le_bytes());
        }
        out
    }

    /// Deserializes a fingerprint from a 256-byte little-endian slice.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != CP_BLOOM_BYTES {
            return None;
        }
        let mut words = [0u64; CP_BLOOM_WORDS];
        let (chunks, _) = bytes.as_chunks::<8>();
        for (idx, chunk) in chunks.iter().enumerate() {
            words[idx] = u64::from_le_bytes(*chunk);
        }
        Some(Self { words })
    }

    /// Number of bits set in this fingerprint (useful for saturation diagnostics).
    pub fn popcount(&self) -> u32 {
        self.words.iter().map(|w| w.count_ones()).sum()
    }

    /// Builds a zero-false-negative fingerprint directly from a parsed class constant pool.
    pub fn from_constant_pool(pool: &[CpEntryFacts]) -> Self {
        let mut bloom = Self::new();
        visit_constant_pool_refs(pool, |event| bloom.record_ref_event(event));
        bloom
    }

    /// Builds a zero-false-negative fingerprint directly from raw JVM classfile bytes in linear
    /// passes over the constant pool, without materializing intermediate `CpEntryFacts`.
    ///
    /// Returns `None` if the classfile header is missing/truncated, contains an unknown
    /// constant-pool tag, overflows `constant_pool_count` on a 2-slot `Long`/`Double` entry, or
    /// holds any dangling/mistyped constant-pool reference.
    pub fn from_classfile_bytes(bytes: &[u8]) -> Option<Self> {
        let mut bloom = Self::new();
        visit_classfile_cp_refs(bytes, |event| bloom.record_ref_event(event))?;
        Some(bloom)
    }

    fn record_ref_event(&mut self, event: CpRefEvent<'_>) {
        match event {
            CpRefEvent::Utf8(bytes) | CpRefEvent::MethodType(bytes) => {
                self.insert_one(DOMAIN_UTF8_EXACT, bytes);
            }
            CpRefEvent::Class(name) => {
                self.insert_one(DOMAIN_CLASS, name);
            }
            CpRefEvent::Integer(value) => {
                self.insert_one(DOMAIN_INT_LIT, &value.to_le_bytes());
            }
            CpRefEvent::Float(bits) => {
                self.insert_one(DOMAIN_FLOAT_LIT, &bits.to_le_bytes());
            }
            CpRefEvent::Long(value) => {
                self.insert_one(DOMAIN_LONG_LIT, &value.to_le_bytes());
            }
            CpRefEvent::Double(bits) => {
                self.insert_one(DOMAIN_DOUBLE_LIT, &bits.to_le_bytes());
            }
            CpRefEvent::String(value) => {
                self.insert_one(DOMAIN_STRING_LIT, value);
            }
            CpRefEvent::FieldRef {
                owner,
                name,
                descriptor,
            } => {
                self.insert_triple(DOMAIN_FIELD_REF, owner, name, descriptor);
                self.insert_pair(DOMAIN_MEMBER_SHAPE, name, descriptor);
                self.insert_pair(DOMAIN_OWNER_MEMBER, owner, name);
            }
            CpRefEvent::MethodRef {
                owner,
                name,
                descriptor,
            } => {
                self.insert_triple(DOMAIN_METHOD_REF, owner, name, descriptor);
                self.insert_pair(DOMAIN_MEMBER_SHAPE, name, descriptor);
                self.insert_pair(DOMAIN_OWNER_MEMBER, owner, name);
            }
            CpRefEvent::NameAndType { name, descriptor } => {
                self.insert_pair(DOMAIN_MEMBER_SHAPE, name, descriptor);
            }
            CpRefEvent::Dynamic { name, descriptor } => {
                self.insert_triple(DOMAIN_FIELD_REF, b"", name, descriptor);
                self.insert_triple(DOMAIN_METHOD_REF, b"", name, descriptor);
                self.insert_pair(DOMAIN_MEMBER_SHAPE, name, descriptor);
            }
            CpRefEvent::InvokeDynamic { name, descriptor } => {
                self.insert_triple(DOMAIN_METHOD_REF, b"", name, descriptor);
                self.insert_pair(DOMAIN_MEMBER_SHAPE, name, descriptor);
            }
        }
    }

    /// Whether the classfile may contain any reference to internal class name `owner`.
    pub fn may_contain_class(&self, owner: &[u8]) -> bool {
        self.test_one(DOMAIN_CLASS, owner) || self.test_one(DOMAIN_UTF8_EXACT, owner)
    }

    /// Whether the classfile may contain a direct or metadata reference to `symbol`.
    ///
    /// When `include_metadata` is `true`, also admits `EnclosingMethod` (`NameAndType`) and
    /// annotation enum/element uses (`Utf8` name + class descriptor), preserving zero false
    /// negatives across every `jarde-query` consumer category.
    pub fn may_contain_symbol(&self, symbol: &SymbolRef, include_metadata: bool) -> bool {
        match symbol {
            SymbolRef::Class { owner } => self.may_contain_class(&owner.0),
            SymbolRef::Field {
                owner,
                name,
                descriptor,
            } => {
                if self.test_triple(DOMAIN_FIELD_REF, &owner.0, &name.0, &descriptor.0) {
                    return true;
                }
                include_metadata
                    && self.may_contain_class(&owner.0)
                    && self.test_one(DOMAIN_UTF8_EXACT, &name.0)
            }
            SymbolRef::Method {
                owner,
                name,
                descriptor,
            } => {
                if self.test_triple(DOMAIN_METHOD_REF, &owner.0, &name.0, &descriptor.0) {
                    return true;
                }
                if !include_metadata {
                    return false;
                }
                if self.may_contain_class(&owner.0)
                    && (self.test_pair(DOMAIN_MEMBER_SHAPE, &name.0, &descriptor.0)
                        || self.test_one(DOMAIN_UTF8_EXACT, &name.0))
                {
                    return true;
                }
                false
            }
        }
    }

    /// Whether the classfile may contain any member reference matching `(name, descriptor)`
    /// regardless of its owner (for hierarchy-aware declaration reference scans).
    pub fn may_contain_member_shape(&self, name: &[u8], descriptor: &[u8]) -> bool {
        self.test_pair(DOMAIN_MEMBER_SHAPE, name, descriptor)
            || (self.test_one(DOMAIN_UTF8_EXACT, name)
                && self.test_one(DOMAIN_UTF8_EXACT, descriptor))
    }

    /// Whether the classfile may contain a signature-polymorphic reference `(owner, name)`
    /// regardless of descriptor.
    pub fn may_contain_owner_member(&self, owner: &[u8], name: &[u8]) -> bool {
        self.test_pair(DOMAIN_OWNER_MEMBER, owner, name)
            || (self.may_contain_class(owner) && self.test_one(DOMAIN_UTF8_EXACT, name))
    }

    /// Whether the classfile may contain string literal `value` (as `CONSTANT_String` or
    /// annotation `CONSTANT_Utf8`).
    pub fn may_contain_string_literal(&self, value: &[u8], include_annotations: bool) -> bool {
        self.test_one(DOMAIN_STRING_LIT, value)
            || (include_annotations && self.test_one(DOMAIN_UTF8_EXACT, value))
    }

    /// Whether the classfile may contain an `int` literal with value `value`.
    pub fn may_contain_int_literal(&self, value: i32) -> bool {
        self.test_one(DOMAIN_INT_LIT, &value.to_le_bytes())
    }

    /// Whether the classfile may contain a `long` literal with value `value`.
    pub fn may_contain_long_literal(&self, value: i64) -> bool {
        self.test_one(DOMAIN_LONG_LIT, &value.to_le_bytes())
    }

    /// Whether the classfile may contain a `float` literal with IEEE-754 bits `bits`.
    pub fn may_contain_float_literal(&self, bits: u32) -> bool {
        self.test_one(DOMAIN_FLOAT_LIT, &bits.to_le_bytes())
    }

    /// Whether the classfile may contain a `double` literal with IEEE-754 bits `bits`.
    pub fn may_contain_double_literal(&self, bits: u64) -> bool {
        self.test_one(DOMAIN_DOUBLE_LIT, &bits.to_le_bytes())
    }

    #[inline]
    fn insert_one(&mut self, domain: u8, data: &[u8]) {
        let (h1, h2) = hash_pair_parts(domain, &[data]);
        self.set_bits(h1, h2);
    }

    #[inline]
    fn test_one(&self, domain: u8, data: &[u8]) -> bool {
        let (h1, h2) = hash_pair_parts(domain, &[data]);
        self.test_bits(h1, h2)
    }

    #[inline]
    fn insert_pair(&mut self, domain: u8, a: &[u8], b: &[u8]) {
        let (h1, h2) = hash_pair_parts(domain, &[a, b]);
        self.set_bits(h1, h2);
    }

    #[inline]
    fn test_pair(&self, domain: u8, a: &[u8], b: &[u8]) -> bool {
        let (h1, h2) = hash_pair_parts(domain, &[a, b]);
        self.test_bits(h1, h2)
    }

    #[inline]
    fn insert_triple(&mut self, domain: u8, a: &[u8], b: &[u8], c: &[u8]) {
        let (h1, h2) = hash_pair_parts(domain, &[a, b, c]);
        self.set_bits(h1, h2);
    }

    #[inline]
    fn test_triple(&self, domain: u8, a: &[u8], b: &[u8], c: &[u8]) -> bool {
        let (h1, h2) = hash_pair_parts(domain, &[a, b, c]);
        self.test_bits(h1, h2)
    }

    #[inline]
    fn set_bits(&mut self, h1: u64, h2: u64) {
        for i in 0..CP_BLOOM_HASH_COUNT {
            let bit = h1.wrapping_add(i.wrapping_mul(h2)) & CP_BLOOM_BITS_MASK;
            let word = (bit >> 6) as usize;
            let mask = 1u64 << (bit & 63);
            self.words[word] |= mask;
        }
    }

    #[inline]
    fn test_bits(&self, h1: u64, h2: u64) -> bool {
        for i in 0..CP_BLOOM_HASH_COUNT {
            let bit = h1.wrapping_add(i.wrapping_mul(h2)) & CP_BLOOM_BITS_MASK;
            let word = (bit >> 6) as usize;
            let mask = 1u64 << (bit & 63);
            if (self.words[word] & mask) == 0 {
                return false;
            }
        }
        true
    }
}

#[inline]
fn read_be_array<const N: usize>(bytes: &[u8], offset: usize) -> Option<[u8; N]> {
    bytes.get(offset..offset.checked_add(N)?)?.try_into().ok()
}

#[inline]
fn read_be_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_be_bytes(read_be_array(bytes, offset)?))
}

#[inline]
fn lookup_slot(slots: &[Option<(u8, usize, usize)>], index: u16) -> Option<(u8, usize, usize)> {
    slots.get(usize::from(index)).copied().flatten()
}

#[inline]
fn lookup_utf8<'a>(
    bytes: &'a [u8],
    slots: &[Option<(u8, usize, usize)>],
    index: u16,
) -> Option<&'a [u8]> {
    let (tag, start, len) = lookup_slot(slots, index)?;
    if tag != CP_TAG_UTF8 {
        return None;
    }
    bytes.get(start + 2..start + len)
}

#[inline]
fn lookup_class_name<'a>(
    bytes: &'a [u8],
    slots: &[Option<(u8, usize, usize)>],
    index: u16,
) -> Option<&'a [u8]> {
    let (tag, start, _) = lookup_slot(slots, index)?;
    if tag != CP_TAG_CLASS {
        return None;
    }
    let name_index = read_be_u16(bytes, start)?;
    lookup_utf8(bytes, slots, name_index)
}

#[inline]
fn lookup_name_and_type<'a>(
    bytes: &'a [u8],
    slots: &[Option<(u8, usize, usize)>],
    index: u16,
) -> Option<(&'a [u8], &'a [u8])> {
    let (tag, start, _) = lookup_slot(slots, index)?;
    if tag != CP_TAG_NAME_AND_TYPE {
        return None;
    }
    let name_index = read_be_u16(bytes, start)?;
    let desc_index = read_be_u16(bytes, start + 2)?;
    Some((
        lookup_utf8(bytes, slots, name_index)?,
        lookup_utf8(bytes, slots, desc_index)?,
    ))
}

#[inline]
fn is_valid_type_prefix(bytes: &[u8], i: usize) -> bool {
    i == 0
        || matches!(
            bytes[i - 1],
            b'(' | b')'
                | b'['
                | b';'
                | b'<'
                | b'>'
                | b':'
                | b'+'
                | b'-'
                | b'*'
                | b'^'
                | b'B'
                | b'C'
                | b'D'
                | b'F'
                | b'I'
                | b'J'
                | b'S'
                | b'Z'
        )
}

struct Frame {
    name: Vec<u8>,
    in_type_args: bool,
}

/// Extracts every internal class name referenced inside a JVM field/method descriptor or generic
/// signature (`Lpkg/Outer<Lpkg/Arg;>.Inner;`) without allocating on ordinary non-descriptor UTF-8.
///
/// Runs BOTH `descriptor_types` (matching `DescriptorCursor::object_name`, which accepts any
/// non-`;` byte inside `L...;` such as `:`, `.`, `<`, `>`, `[`) and the JVMS §4.7.9.1 generic
/// signature scanner so neither descriptor nor signature consumers can experience false negatives.
fn extract_descriptor_and_signature_classes(bytes: &[u8], mut emit: impl FnMut(&[u8])) {
    if !bytes.contains(&b';') {
        return;
    }
    let descriptor_kind = match bytes.first() {
        Some(b'(') => Some(DescriptorKind::Method),
        Some(b'[' | b'L') => Some(DescriptorKind::Field),
        _ => None,
    };
    if let Some(kind) = descriptor_kind
        && let Ok(types) = descriptor_types(bytes, kind)
    {
        for name in &types {
            emit(&name.0);
        }
    }
    // Track nested class-type prefixes and whether each frame is currently inside `<...>` type
    // arguments so generic inner classes like `La/Outer<*Lb/Box<TT;>;>.Inner<TU;>.Leaf;` emit
    // every enclosing and nested binary name without prematurely popping on type variables.
    let mut stack: Vec<Frame> = Vec::new();
    let len = bytes.len();
    let mut i = 0usize;
    while i < len {
        match bytes[i] {
            b'T' => {
                if !is_valid_type_prefix(bytes, i) {
                    i += 1;
                    continue;
                }
                let start = i + 1;
                let mut j = start;
                while j < len && !matches!(bytes[j], b'.' | b';' | b'[' | b'/' | b'<' | b'>' | b':')
                {
                    j += 1;
                }
                if j > start && bytes.get(j) == Some(&b';') {
                    // JVMS §4.7.9.1 `TypeVariableSignature`: `T<Identifier>;`.
                    // Consume through `;` without popping any enclosing class frame.
                    i = j + 1;
                } else {
                    // `TypeParameter` declaration (e.g. `<T:Lp/Foo;>` or `<T::Lp/I;>`) or
                    // non-signature text: advance past `T` without swallowing class bounds.
                    i += 1;
                }
            }
            b'L' => {
                if !is_valid_type_prefix(bytes, i) {
                    i += 1;
                    continue;
                }
                let start = i + 1;
                let mut j = start;
                while j < len && !matches!(bytes[j], b';' | b'<' | b'.' | b':' | b'>' | b'[') {
                    j += 1;
                }
                if j > start
                    && let Some(&delim) = bytes.get(j)
                    && matches!(delim, b';' | b'<' | b'.')
                {
                    let name = &bytes[start..j];
                    emit(name);
                    match delim {
                        b';' => {
                            i = j + 1;
                        }
                        b'<' => {
                            stack.push(Frame {
                                name: name.to_vec(),
                                in_type_args: true,
                            });
                            i = j + 1;
                        }
                        b'.' => {
                            stack.push(Frame {
                                name: name.to_vec(),
                                in_type_args: false,
                            });
                            i = j;
                        }
                        _ => unreachable!(),
                    }
                } else {
                    // `TypeParameter` identifier starting with `L` (e.g. `<L:Lp/Foo;>` or
                    // `<LEFT:Lp/Foo;>`) stopped at `:` or another non-class delimiter: emit and
                    // push nothing, leaving `i = j` so the next iteration handles `:` cleanly.
                    i = j;
                }
            }
            b'<' => {
                if let Some(frame) = stack.last_mut() {
                    frame.in_type_args = true;
                }
                i += 1;
            }
            b'>' => {
                if let Some(frame) = stack.last_mut() {
                    frame.in_type_args = false;
                }
                i += 1;
                if i < len && bytes[i] == b';' {
                    stack.pop();
                    i += 1;
                }
            }
            b'.' => {
                if stack.last().is_none_or(|frame| frame.in_type_args) {
                    i += 1;
                    continue;
                }
                i += 1;
                let start = i;
                while i < len && !matches!(bytes[i], b';' | b'<' | b'.' | b'>') {
                    i += 1;
                }
                if i > start
                    && i < len
                    && let Some(frame) = stack.last_mut()
                {
                    frame.name.push(b'$');
                    frame.name.extend_from_slice(&bytes[start..i]);
                    emit(frame.name.as_slice());
                    if bytes[i] == b';' {
                        stack.pop();
                        i += 1;
                    } else if bytes[i] == b'<' {
                        frame.in_type_args = true;
                        i += 1;
                    }
                }
            }
            b';' => {
                if stack.last().is_some_and(|frame| !frame.in_type_args) {
                    stack.pop();
                }
                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    }
}

/// Deterministic FNV-1a + SplitMix64 double hash over domain tag and length-delimited slices.
#[inline]
fn hash_pair_parts(domain: u8, parts: &[&[u8]]) -> (u64, u64) {
    let mut h1: u64 = 0xcbf2_9ce4_8422_2325 ^ u64::from(domain);
    let mut h2: u64 =
        0x9e37_79b9_7f4a_7c15 ^ (u64::from(domain).wrapping_mul(0x517c_c1b7_2722_0a95));
    for part in parts {
        let len_bytes = (part.len() as u64).to_le_bytes();
        for &b in &len_bytes {
            h1 ^= u64::from(b);
            h1 = h1.wrapping_mul(0x0000_0100_0000_01b3);
            h2 = h2
                .wrapping_add(u64::from(b))
                .wrapping_mul(0xbf58_476d_1ce4_e5b9);
        }
        for &b in *part {
            h1 ^= u64::from(b);
            h1 = h1.wrapping_mul(0x0000_0100_0000_01b3);
            h2 = h2
                .wrapping_add(u64::from(b))
                .wrapping_mul(0x94d0_49bb_1331_11eb);
        }
    }
    h1 ^= h1 >> 30;
    h1 = h1.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    h1 ^= h1 >> 27;
    h1 = h1.wrapping_mul(0x94d0_49bb_1331_11eb);
    h1 ^= h1 >> 31;

    h2 ^= h2 >> 30;
    h2 = h2.wrapping_mul(0x94d0_49bb_1331_11eb);
    h2 ^= h2 >> 27;
    h2 = h2.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    h2 ^= h2 >> 31;
    // Keep h2 odd so double-hashing probes distinct bit slots modulo 2048.
    (h1, h2 | 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ByteSpan, JvmBytes};

    fn entry(index: u16, kind: CpEntryKind) -> CpEntryFacts {
        CpEntryFacts {
            index,
            span: ByteSpan::new(0, 1),
            kind,
        }
    }

    #[test]
    fn cp_bloom_roundtrips_bytes_and_has_zero_false_negatives() {
        let pool = vec![
            entry(
                1,
                CpEntryKind::Class {
                    name_index: 2,
                    name: JvmBytes(b"com/example/AuthFilter".to_vec()),
                },
            ),
            entry(
                2,
                CpEntryKind::Utf8 {
                    bytes: JvmBytes(b"com/example/AuthFilter".to_vec()),
                },
            ),
            entry(
                3,
                CpEntryKind::Class {
                    name_index: 4,
                    name: JvmBytes(b"[[Ljava/util/List;".to_vec()),
                },
            ),
            entry(
                4,
                CpEntryKind::Utf8 {
                    bytes: JvmBytes(b"(Lcom/example/Outer<Ljava/lang/Integer;>.Inner;)V".to_vec()),
                },
            ),
            entry(
                5,
                CpEntryKind::MethodRef {
                    class_index: 1,
                    name_and_type_index: 6,
                    owner: JvmBytes(b"com/example/AuthFilter".to_vec()),
                    name: JvmBytes(b"check".to_vec()),
                    descriptor: JvmBytes(b"(Ljava/lang/String;)Z".to_vec()),
                },
            ),
            entry(
                6,
                CpEntryKind::NameAndType {
                    name_index: 7,
                    descriptor_index: 8,
                    name: JvmBytes(b"check".to_vec()),
                    descriptor: JvmBytes(b"(Ljava/lang/String;)Z".to_vec()),
                },
            ),
            entry(
                7,
                CpEntryKind::Utf8 {
                    bytes: JvmBytes(b"check".to_vec()),
                },
            ),
            entry(
                8,
                CpEntryKind::Utf8 {
                    bytes: JvmBytes(b"(Ljava/lang/String;)Z".to_vec()),
                },
            ),
            entry(
                9,
                CpEntryKind::String {
                    utf8_index: 10,
                    value: JvmBytes(b"bearer-token".to_vec()),
                },
            ),
            entry(
                10,
                CpEntryKind::Utf8 {
                    bytes: JvmBytes(b"bearer-token".to_vec()),
                },
            ),
            entry(11, CpEntryKind::Integer { value: 403 }),
            entry(
                12,
                CpEntryKind::Long {
                    value: 1_000_000_007,
                },
            ),
            entry(
                13,
                CpEntryKind::Float {
                    bits: 12.25f32.to_bits(),
                },
            ),
            entry(
                14,
                CpEntryKind::Double {
                    bits: 45.625f64.to_bits(),
                },
            ),
        ];

        let bloom = CpBloom::from_constant_pool(&pool);
        assert_eq!(CpBloom::from_bytes(&bloom.to_bytes()), Some(bloom));
        assert!(bloom.popcount() > 0 && bloom.popcount() < 512);

        // Zero false negatives across all present classes, descriptors, generic nested classes,
        // methods, member shapes, and literals.
        assert!(bloom.may_contain_class(b"com/example/AuthFilter"));
        assert!(bloom.may_contain_class(b"[[Ljava/util/List;"));
        assert!(bloom.may_contain_class(b"java/util/List"));
        assert!(bloom.may_contain_class(b"com/example/Outer"));
        assert!(bloom.may_contain_class(b"java/lang/Integer"));
        assert!(bloom.may_contain_class(b"com/example/Outer$Inner"));
        assert!(bloom.may_contain_class(b"java/lang/String"));
        assert!(bloom.may_contain_symbol(
            &SymbolRef::Method {
                owner: JvmBytes(b"com/example/AuthFilter".to_vec()),
                name: JvmBytes(b"check".to_vec()),
                descriptor: JvmBytes(b"(Ljava/lang/String;)Z".to_vec()),
            },
            false
        ));
        assert!(bloom.may_contain_member_shape(b"check", b"(Ljava/lang/String;)Z"));
        assert!(bloom.may_contain_owner_member(b"com/example/AuthFilter", b"check"));
        assert!(bloom.may_contain_string_literal(b"bearer-token", false));
        assert!(bloom.may_contain_int_literal(403));
        assert!(bloom.may_contain_long_literal(1_000_000_007));
        assert!(bloom.may_contain_float_literal(12.25f32.to_bits()));
        assert!(bloom.may_contain_double_literal(45.625f64.to_bits()));

        // High pruning power on absent symbols/literals.
        assert!(!bloom.may_contain_class(b"org/completely/UnrelatedClass"));
        assert!(!bloom.may_contain_string_literal(b"definitely-absent-secret", true));
        assert!(!bloom.may_contain_int_literal(999_888));
    }

    fn bloom_from_utf8(sig: &[u8]) -> CpBloom {
        CpBloom::from_constant_pool(&[entry(
            1,
            CpEntryKind::Utf8 {
                bytes: JvmBytes(sig.to_vec()),
            },
        )])
    }

    fn test_budget() -> crate::budget::Budget {
        crate::budget::Budget::new(crate::budget::Limits {
            analysis_steps: 100_000,
            elapsed_millis: u64::MAX,
            ..crate::budget::Limits::default()
        })
    }

    #[test]
    fn generic_signature_extraction_handles_wildcards_type_vars_and_type_params() {
        use crate::signature::{
            parse_class_signature, parse_field_signature, parse_method_signature,
        };

        let field_cases: &[(&[u8], &[&[u8]])] = &[
            (b"Ljava/util/Map<*Lp/Foo;>;", &[b"java/util/Map", b"p/Foo"]),
            (b"Lp/Outer<TT;>.Inner;", &[b"p/Outer", b"p/Outer$Inner"]),
            (
                b"Lp/Outer<*Lp/Box<TT;>;>.Inner<TU;>.Leaf;",
                &[
                    b"p/Outer",
                    b"p/Box",
                    b"p/Outer$Inner",
                    b"p/Outer$Inner$Leaf",
                ],
            ),
            (
                b"Lp/Outer<*+Lp/A<*Lp/B;>;-Lp/C<TT;>.D<*>;>.Inner<TU;>.Leaf;",
                &[
                    b"p/Outer",
                    b"p/A",
                    b"p/B",
                    b"p/C",
                    b"p/C$D",
                    b"p/Outer$Inner",
                    b"p/Outer$Inner$Leaf",
                ],
            ),
            (b"[Lp/Outer<[TT;>.Inner;", &[b"p/Outer", b"p/Outer$Inner"]),
            (
                b"Lp/Outer<Lp/A.B;>.Inner;",
                &[b"p/Outer", b"p/A", b"p/A$B", b"p/Outer$Inner"],
            ),
            (
                b"Ljava/util/List<Lp/Foo(1);>;",
                &[b"java/util/List", b"p/Foo(1)"],
            ),
            (
                b"Lp/Outer(1)<TT;>.Inner;",
                &[b"p/Outer(1)", b"p/Outer(1)$Inner"],
            ),
        ];

        for &(sig, expected) in field_cases {
            let mut budget = test_budget();
            let parsed = parse_field_signature(sig, &mut budget).unwrap_or_else(|e| {
                panic!("field sig {:?} failed: {e}", String::from_utf8_lossy(sig))
            });
            let refs = parsed.class_references(&mut budget).expect("class refs");
            let bloom = bloom_from_utf8(sig);
            for &cls in expected {
                assert!(
                    bloom.may_contain_class(cls),
                    "missing expected class {:?} for field sig {:?}",
                    String::from_utf8_lossy(cls),
                    String::from_utf8_lossy(sig)
                );
            }
            for cls in &refs {
                assert!(
                    bloom.may_contain_class(cls),
                    "CpBloom false negative for parsed field ref {:?} in {:?}",
                    String::from_utf8_lossy(cls),
                    String::from_utf8_lossy(sig)
                );
            }
        }

        let class_cases: &[(&[u8], &[&[u8]])] = &[
            (b"<T:Lp/Foo;>Lp/Bar;", &[b"p/Foo", b"p/Bar"]),
            (
                b"<L:Lp/Foo;R:Lp/Baz;>Lp/Bar;",
                &[b"p/Foo", b"p/Baz", b"p/Bar"],
            ),
            (b"<LEFT:Lp/Foo;>Lp/Bar;", &[b"p/Foo", b"p/Bar"]),
            (
                b"<T::Lp/I;>Lp/Outer<TT;>.Inner;",
                &[b"p/I", b"p/Outer", b"p/Outer$Inner"],
            ),
            (
                b"<T:Lp/Outer<TT;>.Inner;L:Lp/Other;>Lp/Base<TT;TL;>;",
                &[b"p/Outer", b"p/Outer$Inner", b"p/Other", b"p/Base"],
            ),
            (
                b"<BL:Lp/Foo;IT:Lp/Bar;TL:Lp/Qux;>Lp/Sub<TBL;TIT;TTL;>;Lp/Iface<*Lp/Arg;>;",
                &[b"p/Foo", b"p/Bar", b"p/Qux", b"p/Sub", b"p/Iface", b"p/Arg"],
            ),
        ];

        for &(sig, expected) in class_cases {
            let mut budget = test_budget();
            let parsed = parse_class_signature(sig, &mut budget).unwrap_or_else(|e| {
                panic!("class sig {:?} failed: {e}", String::from_utf8_lossy(sig))
            });
            let refs = parsed.class_references(&mut budget).expect("class refs");
            let bloom = bloom_from_utf8(sig);
            for &cls in expected {
                assert!(
                    bloom.may_contain_class(cls),
                    "missing expected class {:?} for class sig {:?}",
                    String::from_utf8_lossy(cls),
                    String::from_utf8_lossy(sig)
                );
            }
            for cls in &refs {
                assert!(
                    bloom.may_contain_class(cls),
                    "CpBloom false negative for parsed class ref {:?} in {:?}",
                    String::from_utf8_lossy(cls),
                    String::from_utf8_lossy(sig)
                );
            }
        }

        let method_cases: &[(&[u8], &[&[u8]])] = &[
            (
                b"<E:Ljava/lang/Exception;L:Lp/Bound;>(IZLp/Outer<*Lp/Box<TE;>;>.Inner<TL;>.Leaf;TE;)Lp/Ret<TL;>.Sub;^TE;^Lp/MyEx<TE;>;",
                &[
                    b"java/lang/Exception",
                    b"p/Bound",
                    b"p/Outer",
                    b"p/Box",
                    b"p/Outer$Inner",
                    b"p/Outer$Inner$Leaf",
                    b"p/Ret",
                    b"p/Ret$Sub",
                    b"p/MyEx",
                ],
            ),
            (
                b"<T::Lp/I;>(TT;Ljava/util/Map<*Lp/Val;>;)V",
                &[b"p/I", b"java/util/Map", b"p/Val"],
            ),
        ];

        for &(sig, expected) in method_cases {
            let mut budget = test_budget();
            let parsed = parse_method_signature(sig, &mut budget).unwrap_or_else(|e| {
                panic!("method sig {:?} failed: {e}", String::from_utf8_lossy(sig))
            });
            let refs = parsed.class_references(&mut budget).expect("class refs");
            let bloom = bloom_from_utf8(sig);
            for &cls in expected {
                assert!(
                    bloom.may_contain_class(cls),
                    "missing expected class {:?} for method sig {:?}",
                    String::from_utf8_lossy(cls),
                    String::from_utf8_lossy(sig)
                );
            }
            for cls in &refs {
                assert!(
                    bloom.may_contain_class(cls),
                    "CpBloom false negative for parsed method ref {:?} in {:?}",
                    String::from_utf8_lossy(cls),
                    String::from_utf8_lossy(sig)
                );
            }
        }

        // Descriptor differential check for JVMS-legal class names containing `(` / `)`.
        {
            use crate::classfile::{DescriptorKind, descriptor_types};

            let desc = b"(Lp/Foo(1);)V";
            let types = descriptor_types(desc, DescriptorKind::Method).expect("method descriptor");
            let bloom = bloom_from_utf8(desc);
            assert!(bloom.may_contain_class(b"p/Foo(1)"));
            for cls in &types {
                assert!(
                    bloom.may_contain_class(&cls.0),
                    "CpBloom false negative for parsed method descriptor ref {:?} in {:?}",
                    String::from_utf8_lossy(&cls.0),
                    String::from_utf8_lossy(desc)
                );
            }
        }

        // Exact UTF-8 fallback in `may_contain_class`: an internal name stored only as a Utf8
        // entry (without `CONSTANT_Class` or `L...;` descriptor) is still matched.
        let utf8_only = bloom_from_utf8(b"com/example/RawInternalOnly");
        assert!(utf8_only.may_contain_class(b"com/example/RawInternalOnly"));
        assert!(!utf8_only.may_contain_class(b"com/example/DifferentClass"));
    }

    fn push_utf8(pool: &mut Vec<u8>, text: &[u8]) {
        pool.push(CP_TAG_UTF8);
        pool.extend_from_slice(&u16::try_from(text.len()).unwrap().to_be_bytes());
        pool.extend_from_slice(text);
    }

    fn build_full_tag_classfile() -> Vec<u8> {
        let mut pool = Vec::new();
        // #1 Utf8 "p/Full"
        push_utf8(&mut pool, b"p/Full");
        // #2 Class #1
        pool.extend_from_slice(&[CP_TAG_CLASS, 0, 1]);
        // #3 Utf8 "java/lang/Object"
        push_utf8(&mut pool, b"java/lang/Object");
        // #4 Class #3
        pool.extend_from_slice(&[CP_TAG_CLASS, 0, 3]);
        // #5 Utf8 "f"
        push_utf8(&mut pool, b"f");
        // #6 Utf8 "I"
        push_utf8(&mut pool, b"I");
        // #7 NameAndType #5:#6
        pool.extend_from_slice(&[CP_TAG_NAME_AND_TYPE, 0, 5, 0, 6]);
        // #8 FieldRef #2.#7
        pool.extend_from_slice(&[CP_TAG_FIELD_REF, 0, 2, 0, 7]);
        // #9 Utf8 "m"
        push_utf8(&mut pool, b"m");
        // #10 Utf8 "(Lp/Outer<*Lp/Box<TT;>;>.Inner;)V"
        push_utf8(&mut pool, b"(Lp/Outer<*Lp/Box<TT;>;>.Inner;)V");
        // #11 NameAndType #9:#10
        pool.extend_from_slice(&[CP_TAG_NAME_AND_TYPE, 0, 9, 0, 10]);
        // #12 MethodRef #2.#11
        pool.extend_from_slice(&[CP_TAG_METHOD_REF, 0, 2, 0, 11]);
        // #13 InterfaceMethodRef #4.#11
        pool.extend_from_slice(&[CP_TAG_INTERFACE_METHOD_REF, 0, 4, 0, 11]);
        // #14 Utf8 "hello-string"
        push_utf8(&mut pool, b"hello-string");
        // #15 String #14
        pool.extend_from_slice(&[CP_TAG_STRING, 0, 14]);
        // #16 Integer -123456
        pool.push(CP_TAG_INTEGER);
        pool.extend_from_slice(&(-123_456_i32).to_be_bytes());
        // #17 Float -0.0f32
        pool.push(CP_TAG_FLOAT);
        pool.extend_from_slice(&(-0.0_f32).to_bits().to_be_bytes());
        // #18..#19 Long 0x0102030405060708
        pool.push(CP_TAG_LONG);
        pool.extend_from_slice(&0x0102_0304_0506_0708_i64.to_be_bytes());
        // #20..#21 Double NaN payload
        pool.push(CP_TAG_DOUBLE);
        pool.extend_from_slice(&0x7ff8_0000_0000_0042_u64.to_be_bytes());
        // #22 MethodHandle (REF_invokeStatic = 6 -> #12)
        pool.extend_from_slice(&[CP_TAG_METHOD_HANDLE, 6, 0, 12]);
        // #23 MethodType #10
        pool.extend_from_slice(&[CP_TAG_METHOD_TYPE, 0, 10]);
        // #24 Dynamic bsm=0 nat=#7
        pool.extend_from_slice(&[CP_TAG_DYNAMIC, 0, 0, 0, 7]);
        // #25 InvokeDynamic bsm=0 nat=#11
        pool.extend_from_slice(&[CP_TAG_INVOKE_DYNAMIC, 0, 0, 0, 11]);
        // #26 Utf8 "[[Lp/Elem;"
        push_utf8(&mut pool, b"[[Lp/Elem;");
        // #27 Class #26
        pool.extend_from_slice(&[CP_TAG_CLASS, 0, 26]);
        // #28 Module #1
        pool.extend_from_slice(&[CP_TAG_MODULE, 0, 1]);
        // #29 Package #1
        pool.extend_from_slice(&[CP_TAG_PACKAGE, 0, 1]);

        let count = 30u16;
        let mut bytes = 0xCAFE_BABEu32.to_be_bytes().to_vec();
        bytes.extend_from_slice(&0u16.to_be_bytes());
        bytes.extend_from_slice(&61u16.to_be_bytes());
        bytes.extend_from_slice(&count.to_be_bytes());
        bytes.extend_from_slice(&pool);
        bytes.extend_from_slice(&0x0021u16.to_be_bytes()); // access_flags
        bytes.extend_from_slice(&2u16.to_be_bytes()); // this_class
        bytes.extend_from_slice(&4u16.to_be_bytes()); // super_class
        for _ in 0..4 {
            bytes.extend_from_slice(&0u16.to_be_bytes());
        }
        bytes
    }

    #[test]
    fn from_classfile_bytes_matches_from_constant_pool_and_rejects_malformed_inputs() {
        use crate::classfile::class_constant_pool;

        let valid = build_full_tag_classfile();
        let budget = test_budget();
        let parsed_cp = class_constant_pool(&valid, &budget).expect("valid constant pool");
        let expected = CpBloom::from_constant_pool(&parsed_cp);
        let actual = CpBloom::from_classfile_bytes(&valid);
        assert_eq!(actual, Some(expected));

        let bloom = actual.unwrap();
        assert!(bloom.may_contain_class(b"p/Full"));
        assert!(bloom.may_contain_class(b"p/Elem"));
        assert!(bloom.may_contain_class(b"p/Outer$Inner"));
        assert!(bloom.may_contain_class(b"p/Box"));
        assert!(bloom.may_contain_float_literal((-0.0_f32).to_bits()));
        assert!(bloom.may_contain_double_literal(0x7ff8_0000_0000_0042_u64));
        assert!(bloom.may_contain_int_literal(-123_456));
        assert!(bloom.may_contain_long_literal(0x0102_0304_0506_0708));
        assert!(bloom.may_contain_string_literal(b"hello-string", false));

        // 1. Short / bad magic / count == 0
        assert_eq!(CpBloom::from_classfile_bytes(&[]), None);
        assert_eq!(CpBloom::from_classfile_bytes(&valid[..9]), None);
        let mut bad_magic = valid.clone();
        bad_magic[0] = 0x00;
        assert_eq!(CpBloom::from_classfile_bytes(&bad_magic), None);
        let mut zero_count = vec![0xCA, 0xFE, 0xBA, 0xBE, 0, 0, 0, 52, 0, 0];
        assert_eq!(CpBloom::from_classfile_bytes(&zero_count), None);
        // Empty constant pool (count == 1) is structurally valid.
        zero_count[9] = 1;
        assert_eq!(
            CpBloom::from_classfile_bytes(&zero_count),
            Some(CpBloom::new())
        );

        // 2. Truncated inside CP payload
        assert_eq!(CpBloom::from_classfile_bytes(&valid[..20]), None);

        // 3. Unknown CP tag
        let mut unknown_tag = vec![0xCA, 0xFE, 0xBA, 0xBE, 0, 0, 0, 52, 0, 2];
        unknown_tag.extend_from_slice(&[2, 0, 0, 0, 0]);
        assert_eq!(CpBloom::from_classfile_bytes(&unknown_tag), None);

        // 4. Long overflowing at slot `count - 1` (`count = 2`, slot 1 is Long -> slot becomes 3 != 2)
        let mut overflowing_long = vec![0xCA, 0xFE, 0xBA, 0xBE, 0, 0, 0, 52, 0, 2];
        overflowing_long.push(CP_TAG_LONG);
        overflowing_long.extend_from_slice(&[0u8; 8]);
        assert_eq!(CpBloom::from_classfile_bytes(&overflowing_long), None);

        // 5. Out-of-bounds / zero / continuation-slot reference
        let mut zero_ref = vec![0xCA, 0xFE, 0xBA, 0xBE, 0, 0, 0, 52, 0, 2];
        zero_ref.extend_from_slice(&[CP_TAG_CLASS, 0, 0]);
        assert_eq!(CpBloom::from_classfile_bytes(&zero_ref), None);

        let mut oob_ref = vec![0xCA, 0xFE, 0xBA, 0xBE, 0, 0, 0, 52, 0, 2];
        oob_ref.extend_from_slice(&[CP_TAG_CLASS, 0, 9]);
        assert_eq!(CpBloom::from_classfile_bytes(&oob_ref), None);

        // Slot #1..#2 = Long, Slot #3 = Class pointing to continuation slot #2
        let mut cont_ref = vec![0xCA, 0xFE, 0xBA, 0xBE, 0, 0, 0, 52, 0, 4];
        cont_ref.push(CP_TAG_LONG);
        cont_ref.extend_from_slice(&[0u8; 8]);
        cont_ref.extend_from_slice(&[CP_TAG_CLASS, 0, 2]);
        assert_eq!(CpBloom::from_classfile_bytes(&cont_ref), None);

        // 6. Wrong target tag (Class pointing to Integer, MethodHandle pointing to FieldRef for invokeStatic)
        let mut wrong_tag = vec![0xCA, 0xFE, 0xBA, 0xBE, 0, 0, 0, 52, 0, 3];
        wrong_tag.push(CP_TAG_INTEGER);
        wrong_tag.extend_from_slice(&42i32.to_be_bytes());
        wrong_tag.extend_from_slice(&[CP_TAG_CLASS, 0, 1]);
        assert_eq!(CpBloom::from_classfile_bytes(&wrong_tag), None);
    }

    #[test]
    fn shared_enumerator_covers_nonstandard_descriptors_and_matches_descriptor_types() {
        use std::collections::BTreeSet;

        type DescriptorCase<'a> = (&'a [u8], DescriptorKind, &'a [&'a [u8]]);
        let cases: &[DescriptorCase<'_>] = &[
            (b"Lp/Foo:Bar;", DescriptorKind::Field, &[b"p/Foo:Bar"]),
            (
                b"Lp/Foo.Bar;",
                DescriptorKind::Field,
                &[b"p/Foo.Bar", b"p/Foo", b"p/Foo$Bar"],
            ),
            (b"Lp/Foo[0];", DescriptorKind::Field, &[b"p/Foo[0]"]),
            (b"[[Lp/Foo:Bar;", DescriptorKind::Field, &[b"p/Foo:Bar"]),
            (b"Lp/Foo<1>;", DescriptorKind::Field, &[b"p/Foo<1>"]),
            (b"Lp/Foo>1;", DescriptorKind::Field, &[b"p/Foo>1"]),
            (
                b"(Lp/Foo:Bar;Lp/Foo.Bar;[Lp/Foo[0];)Lp/Ret<2>;",
                DescriptorKind::Method,
                &[b"p/Foo:Bar", b"p/Foo.Bar", b"p/Foo[0]", b"p/Ret<2>"],
            ),
        ];

        for &(desc, kind, expected) in cases {
            let parsed = descriptor_types(desc, kind).unwrap_or_else(|e| {
                panic!("descriptor {:?} failed: {e}", String::from_utf8_lossy(desc))
            });
            let mut classes = BTreeSet::new();
            visit_constant_pool_refs(
                &[entry(
                    1,
                    CpEntryKind::Utf8 {
                        bytes: JvmBytes(desc.to_vec()),
                    },
                )],
                |ev| {
                    if let CpRefEvent::Class(cls) = ev {
                        classes.insert(cls.to_vec());
                    }
                },
            );
            let bloom = bloom_from_utf8(desc);
            for &cls in expected {
                assert!(
                    classes.contains(cls),
                    "enumerator missed {:?} in {:?}",
                    String::from_utf8_lossy(cls),
                    String::from_utf8_lossy(desc)
                );
                assert!(
                    bloom.may_contain_class(cls),
                    "CpBloom missed {:?} in {:?}",
                    String::from_utf8_lossy(cls),
                    String::from_utf8_lossy(desc)
                );
            }
            for cls in &parsed {
                assert!(
                    classes.contains(&cls.0),
                    "enumerator missed descriptor_types output {:?} in {:?}",
                    String::from_utf8_lossy(&cls.0),
                    String::from_utf8_lossy(desc)
                );
                assert!(bloom.may_contain_class(&cls.0));
            }
        }
    }

    #[test]
    fn shared_enumerator_covers_all_17_tags_dynamic_enclosing_and_rejects_malformed_atomically() {
        use crate::classfile::class_constant_pool;
        use std::collections::BTreeSet;

        let valid = build_full_tag_classfile();
        let budget = test_budget();
        let parsed_cp = class_constant_pool(&valid, &budget).expect("valid constant pool");

        let mut from_pool_classes: BTreeSet<Vec<u8>> = BTreeSet::new();
        let mut from_pool_shapes: BTreeSet<(Vec<u8>, Vec<u8>)> = BTreeSet::new();
        let mut from_pool_dynamic = false;
        let mut from_pool_indy = false;
        visit_constant_pool_refs(&parsed_cp, |ev| match ev {
            CpRefEvent::Class(cls) => {
                from_pool_classes.insert(cls.to_vec());
            }
            CpRefEvent::FieldRef {
                name, descriptor, ..
            }
            | CpRefEvent::MethodRef {
                name, descriptor, ..
            }
            | CpRefEvent::NameAndType { name, descriptor } => {
                from_pool_shapes.insert((name.to_vec(), descriptor.to_vec()));
            }
            CpRefEvent::Dynamic { name, descriptor } => {
                from_pool_dynamic = true;
                from_pool_shapes.insert((name.to_vec(), descriptor.to_vec()));
            }
            CpRefEvent::InvokeDynamic { name, descriptor } => {
                from_pool_indy = true;
                from_pool_shapes.insert((name.to_vec(), descriptor.to_vec()));
            }
            _ => {}
        });

        let mut from_bytes_classes: BTreeSet<Vec<u8>> = BTreeSet::new();
        let mut from_bytes_shapes: BTreeSet<(Vec<u8>, Vec<u8>)> = BTreeSet::new();
        let mut from_bytes_dynamic = false;
        let mut from_bytes_indy = false;
        assert_eq!(
            visit_classfile_cp_refs(&valid, |ev| match ev {
                CpRefEvent::Class(cls) => {
                    from_bytes_classes.insert(cls.to_vec());
                }
                CpRefEvent::FieldRef {
                    name, descriptor, ..
                }
                | CpRefEvent::MethodRef {
                    name, descriptor, ..
                }
                | CpRefEvent::NameAndType { name, descriptor } => {
                    from_bytes_shapes.insert((name.to_vec(), descriptor.to_vec()));
                }
                CpRefEvent::Dynamic { name, descriptor } => {
                    from_bytes_dynamic = true;
                    from_bytes_shapes.insert((name.to_vec(), descriptor.to_vec()));
                }
                CpRefEvent::InvokeDynamic { name, descriptor } => {
                    from_bytes_indy = true;
                    from_bytes_shapes.insert((name.to_vec(), descriptor.to_vec()));
                }
                _ => {}
            }),
            Some(())
        );
        assert_eq!(from_pool_classes, from_bytes_classes);
        assert_eq!(from_pool_shapes, from_bytes_shapes);
        assert!(from_pool_dynamic && from_bytes_dynamic);
        assert!(from_pool_indy && from_bytes_indy);

        // EnclosingMethod shape: CONSTANT_Class + standalone CONSTANT_NameAndType (no MethodRef).
        let mut enclosing_pool = Vec::new();
        push_utf8(&mut enclosing_pool, b"p/Enclosing");
        enclosing_pool.extend_from_slice(&[CP_TAG_CLASS, 0, 1]);
        push_utf8(&mut enclosing_pool, b"outerMethod");
        push_utf8(&mut enclosing_pool, b"(Lp/Foo:Bar;)V");
        enclosing_pool.extend_from_slice(&[CP_TAG_NAME_AND_TYPE, 0, 3, 0, 4]);
        let mut enclosing_cf = 0xCAFE_BABEu32.to_be_bytes().to_vec();
        enclosing_cf.extend_from_slice(&0u16.to_be_bytes());
        enclosing_cf.extend_from_slice(&52u16.to_be_bytes());
        enclosing_cf.extend_from_slice(&6u16.to_be_bytes());
        enclosing_cf.extend_from_slice(&enclosing_pool);
        let mut enc_classes = BTreeSet::new();
        let mut enc_shapes = BTreeSet::new();
        assert_eq!(
            visit_classfile_cp_refs(&enclosing_cf, |ev| match ev {
                CpRefEvent::Class(cls) => {
                    enc_classes.insert(cls.to_vec());
                }
                CpRefEvent::NameAndType { name, descriptor } => {
                    enc_shapes.insert((name.to_vec(), descriptor.to_vec()));
                }
                _ => {}
            }),
            Some(())
        );
        assert!(enc_classes.contains(b"p/Enclosing".as_slice()));
        assert!(enc_classes.contains(b"p/Foo:Bar".as_slice()));
        assert!(enc_shapes.contains(&(b"outerMethod".to_vec(), b"(Lp/Foo:Bar;)V".to_vec())));

        // Atomic rejection: a valid prefix followed by a dangling ref emits ZERO events.
        let mut partial_bad = Vec::new();
        push_utf8(&mut partial_bad, b"p/ValidPrefix");
        partial_bad.extend_from_slice(&[CP_TAG_CLASS, 0, 1]);
        partial_bad.extend_from_slice(&[CP_TAG_CLASS, 0, 99]); // dangling
        let mut partial_cf = 0xCAFE_BABEu32.to_be_bytes().to_vec();
        partial_cf.extend_from_slice(&0u16.to_be_bytes());
        partial_cf.extend_from_slice(&52u16.to_be_bytes());
        partial_cf.extend_from_slice(&4u16.to_be_bytes());
        partial_cf.extend_from_slice(&partial_bad);
        let mut emitted = 0usize;
        assert_eq!(visit_classfile_cp_refs(&partial_cf, |_| emitted += 1), None);
        assert_eq!(emitted, 0);
    }

    #[test]
    fn shared_enumerator_has_zero_saturation_false_positives_on_large_constant_pool() {
        use std::collections::BTreeSet;

        // Build a large synthetic classfile with 800 distinct classes + 800 distinct member shapes
        // that heavily saturates a 2048-bit CpBloom, verifying exact set extraction never reports
        // an unrelated class or member shape.
        let mut pool = Vec::new();
        let mut slot_count: u16 = 1;
        for i in 0..800u16 {
            let cls_name = format!("com/heavy/GeneratedClass_{i:04}");
            let utf_cls = slot_count;
            push_utf8(&mut pool, cls_name.as_bytes());
            slot_count += 1;

            let cls_idx = slot_count;
            pool.push(CP_TAG_CLASS);
            pool.extend_from_slice(&utf_cls.to_be_bytes());
            slot_count += 1;

            let m_name = format!("method_{i:04}");
            let utf_name = slot_count;
            push_utf8(&mut pool, m_name.as_bytes());
            slot_count += 1;

            let m_desc = format!("(L{cls_name};)I");
            let utf_desc = slot_count;
            push_utf8(&mut pool, m_desc.as_bytes());
            slot_count += 1;

            let nat_idx = slot_count;
            pool.push(CP_TAG_NAME_AND_TYPE);
            pool.extend_from_slice(&utf_name.to_be_bytes());
            pool.extend_from_slice(&utf_desc.to_be_bytes());
            slot_count += 1;

            pool.push(CP_TAG_METHOD_REF);
            pool.extend_from_slice(&cls_idx.to_be_bytes());
            pool.extend_from_slice(&nat_idx.to_be_bytes());
            slot_count += 1;
        }
        let mut cf = 0xCAFE_BABEu32.to_be_bytes().to_vec();
        cf.extend_from_slice(&0u16.to_be_bytes());
        cf.extend_from_slice(&52u16.to_be_bytes());
        cf.extend_from_slice(&slot_count.to_be_bytes());
        cf.extend_from_slice(&pool);

        let bloom = CpBloom::from_classfile_bytes(&cf).expect("valid large classfile");
        assert!(
            bloom.popcount() > 1900,
            "expected heavy CpBloom saturation, got {} bits",
            bloom.popcount()
        );

        let mut exact_classes = BTreeSet::new();
        let mut exact_shapes = BTreeSet::new();
        assert_eq!(
            visit_classfile_cp_refs(&cf, |ev| match ev {
                CpRefEvent::Class(cls) => {
                    exact_classes.insert(cls.to_vec());
                }
                CpRefEvent::FieldRef {
                    name, descriptor, ..
                }
                | CpRefEvent::MethodRef {
                    name, descriptor, ..
                }
                | CpRefEvent::NameAndType { name, descriptor }
                | CpRefEvent::Dynamic { name, descriptor }
                | CpRefEvent::InvokeDynamic { name, descriptor } => {
                    exact_shapes.insert((name.to_vec(), descriptor.to_vec()));
                }
                _ => {}
            }),
            Some(())
        );
        assert_eq!(exact_classes.len(), 800);
        assert_eq!(exact_shapes.len(), 800);
        // Zero false positives on absent classes and member shapes (including common names).
        for probe in 0..200u16 {
            let absent_cls = format!("org/unrelated/Absent_{probe:04}");
            assert!(!exact_classes.contains(absent_cls.as_bytes()));
            assert!(!exact_shapes.contains(&(b"<init>".to_vec(), b"()V".to_vec())));
            assert!(!exact_shapes.contains(&(
                format!("method_{probe:04}").into_bytes(),
                b"(Ljava/lang/Object;)V".to_vec()
            )));
        }
    }
}
