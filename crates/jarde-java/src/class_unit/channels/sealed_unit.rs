//! Class-level proof that a `sealed` class's `permits` list is the one its source states (JV 1.1).
//!
//! The caller has a prepared physical class. This channel proves only the class declaration side:
//! the class is a Java 17 top-level public concrete class whose direct superclass is
//! `java/lang/Object`, it carries exactly one legal `PermittedSubclasses` attribute, and that
//! attribute names a non-empty, duplicate-free list of internal names that are not the class
//! itself and share its package. The base's and every permitted name's simple name is spellable
//! and not a Java 17 restricted type identifier.
//! Whether a permitted class is physically bound to this base, and its `final`/`non-sealed`
//! modifier, is a later proof; nothing here resolves the names.

use jarde_reader::budget::Budget;
use jarde_reader::classfile::{ClassFacts, OutputLevel, attribute_facts, cp_class_name};
use jarde_reader::model::JvmBytes;
use jarde_reader::modern::modern_facts;
use jarde_reader::prepared::PreparedClass;

use crate::SourceTarget;
use crate::declaration::{restricted_unit_name, undeclarable_type_identifier};
use crate::facts::{ACC_ABSTRACT, ACC_ANNOTATION, ACC_INTERFACE, ACC_PUBLIC};

/// JVMS 4.1 `ACC_FINAL`.
const ACC_FINAL: u16 = 0x0010;
/// JVMS 4.1 `ACC_ENUM`.
const ACC_ENUM: u16 = 0x4000;
use crate::names::{class_package_name, class_simple_name, source_class_name};
use jarde_reader::budget::CountedBudgetDimension;

use crate::stop::{StopReason, charge, stop_from_error};

/// Declaration kind of a proved Java 17+ `sealed` base type.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SealedBaseKind {
    Class,
    AbstractClass,
    Interface,
}

/// Proved permitted direct subtype of a sealed base, carrying both its standalone and
/// nested-within-base source spellings (when nested directly in the base).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProvedSealedChild {
    pub internal_name: JvmBytes,
    pub standalone_name: String,
    pub nested_name: Option<String>,
}

/// What one prepared physical class is, as a `sealed` source candidate.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SealedBaseDecision {
    /// The class carries no `PermittedSubclasses` attribute: not this proof's subject.
    NotSealed,
    /// A `PermittedSubclasses` attribute is present but the class is not a sealed base whose
    /// `permits` list this slice can state; the text names the first refusal.
    Refused(String),
    /// The base declaration and its `permits` list are proved.
    Proved(ProvedSealedBase),
}

/// A sealed base whose declaration javac regenerates from these facts.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProvedSealedBase {
    /// Visibility flags (`ACC_PUBLIC` or package-private `0`).
    pub access_flags: u16,
    /// Whether this sealed base is a concrete class, abstract class, or interface.
    pub kind: SealedBaseKind,
    /// The class's internal name, exactly as the class file states it.
    pub internal_name: JvmBytes,
    /// The class's Java simple name.
    pub simple_name: String,
    /// Direct superclass spelling when a class extends a class other than `java.lang.Object`.
    pub super_class: Option<String>,
    /// Direct interface spellings in classfile order.
    pub interfaces: Vec<String>,
    /// The permitted internal names in the attribute's declaration order.
    pub permitted: Vec<JvmBytes>,
}

/// JVMS 4.1 `ACC_SUPER`: every class javac compiles sets it; it states invocation dispatch only.
const ACC_SUPER: u16 = 0x0020;
const OBJECT_SUPER: &[u8] = b"java/lang/Object";

fn refuse(reason: impl Into<String>) -> Result<SealedBaseDecision, StopReason> {
    Ok(SealedBaseDecision::Refused(reason.into()))
}

pub fn prove_prepared_sealed_base(
    prepared: &PreparedClass,
    budget: &mut Budget,
) -> Result<SealedBaseDecision, StopReason> {
    budget
        .poll()
        .map_err(|error| stop_from_error(budget, error, None))?;
    let facts = prepared.class_facts();
    let shells = facts
        .attributes
        .iter()
        .filter(|shell| shell.name.raw().0 == b"PermittedSubclasses")
        .count();
    match shells {
        0 => return Ok(SealedBaseDecision::NotSealed),
        1 => {}
        _ => return refuse("the class declares more than one PermittedSubclasses attribute"),
    }
    let modern = match modern_facts(prepared.bytes(), facts, OutputLevel::Java8, budget) {
        Ok(modern) => modern,
        Err(
            error @ (jarde_reader::error::Error::Cancelled { .. }
            | jarde_reader::error::Error::BudgetExceeded { .. }),
        ) => {
            return Err(stop_from_error(budget, error, None));
        }
        Err(_) => return refuse("the PermittedSubclasses attribute does not read"),
    };
    let Some(permitted) = &modern.permitted_subclasses else {
        return refuse("the PermittedSubclasses attribute is not legal for this class file");
    };

    let internal_name = facts.this_class.raw();
    if !crate::facts::is_standard_classfile_at_least(
        facts.major_version,
        facts.minor_version,
        crate::facts::JAVA_17_MAJOR,
    ) {
        return refuse("class file version is not a standard release >= 61.0");
    }
    let base_flags = facts.access_flags & !ACC_PUBLIC;
    let kind = if base_flags == ACC_SUPER {
        SealedBaseKind::Class
    } else if base_flags == ACC_ABSTRACT | ACC_SUPER {
        SealedBaseKind::AbstractClass
    } else if base_flags == ACC_INTERFACE | ACC_ABSTRACT {
        SealedBaseKind::Interface
    } else {
        return refuse("sealed base flags are outside class, abstract class, or interface");
    };
    let super_class = match facts
        .super_class
        .as_ref()
        .map(|name| name.raw().0.as_slice())
    {
        Some(OBJECT_SUPER) => None,
        Some(_) if kind == SealedBaseKind::Interface => {
            return refuse("sealed interface direct superclass is not java/lang/Object");
        }
        Some(_) => {
            let Some(raw) = facts.super_class.as_ref().map(|name| name.raw()) else {
                return refuse("sealed base superclass is missing");
            };
            let Some(spelled) = source_class_name(raw) else {
                return refuse("sealed base superclass has no faithful source name");
            };
            Some(spelled)
        }
        None => return refuse("sealed base has no direct superclass"),
    };
    let mut interfaces = Vec::with_capacity(facts.interfaces.len());
    for iface in &facts.interfaces {
        let Some(spelled) = source_class_name(iface.raw()) else {
            return refuse("a sealed base interface has no faithful source name");
        };
        interfaces.push(spelled);
    }
    // A row of `InnerClasses` naming this class states a nesting relation; unrelated rows
    // (a `MethodHandles$Lookup` or nested permitted member rows) say nothing about this top-level base.
    let class_attributes = match attribute_facts(
        prepared.bytes(),
        &facts.attributes,
        &facts.constant_pool,
        budget,
    ) {
        Ok(attributes) => attributes,
        Err(
            error @ (jarde_reader::error::Error::Cancelled { .. }
            | jarde_reader::error::Error::BudgetExceeded { .. }),
        ) => {
            return Err(stop_from_error(budget, error, None));
        }
        Err(_) => return refuse("a class attribute does not read"),
    };
    for row in &class_attributes.inner_classes {
        match cp_class_name(&facts.constant_pool, row.class_index) {
            Ok(name) if name.0 == internal_name.0 => {
                return refuse("the sealed base is nested, not a top-level class");
            }
            Ok(_) => {}
            Err(_) => return refuse("an InnerClasses row does not name a class"),
        }
    }
    if facts.attributes.iter().any(|shell| {
        !matches!(
            shell.name.raw().0.as_slice(),
            b"SourceFile"
                | b"InnerClasses"
                | b"PermittedSubclasses"
                | b"NestMembers"
                | b"BootstrapMethods"
        )
    }) {
        return refuse("the class declares an attribute this slice cannot reproduce");
    }
    if permitted.permitted.is_empty() {
        return refuse("the permits list is empty");
    }
    let Some(simple_name) = class_simple_name(&internal_name.0) else {
        return refuse("the class name is not a spellable Java simple name");
    };
    if let Some((name, position)) = restricted_unit_name(SourceTarget::JAVA_17, &facts.this_class) {
        return refuse(format!(
            "`{name}` cannot be declared as {position} in Java 17"
        ));
    }
    let mut seen: Vec<&[u8]> = Vec::with_capacity(permitted.permitted.len());
    for name in &permitted.permitted {
        budget
            .poll()
            .map_err(|error| stop_from_error(budget, error, None))?;
        if name.0 == internal_name.0 {
            return refuse("the permits list names the base itself");
        }
        if class_package_name(&name.0) != class_package_name(&internal_name.0) {
            return refuse("a permitted class is not in the base's package");
        }
        if seen.contains(&name.0.as_slice()) {
            return refuse("the permits list names one class twice");
        }
        let Some(simple) = class_simple_name(&name.0) else {
            return refuse("a permitted class name is not a spellable Java simple name");
        };
        if undeclarable_type_identifier(SourceTarget::JAVA_17, simple.as_bytes()).is_some() {
            return refuse("a permitted class name is a Java 17 restricted type identifier");
        }
        seen.push(&name.0);
    }
    Ok(SealedBaseDecision::Proved(ProvedSealedBase {
        access_flags: facts.access_flags & ACC_PUBLIC,
        kind,
        internal_name: internal_name.clone(),
        simple_name,
        super_class,
        interfaces,
        permitted: permitted.permitted.clone(),
    }))
}

/// Proves that one selected physical class is a valid direct permitted subtype (`final`,
/// `sealed`, or `non-sealed`; top-level or direct nested member of the base) of a proved sealed
/// base, returning both its standalone simple name and optional `Base.Member` nested name.
pub fn prove_sealed_child_detail(
    base: &ProvedSealedBase,
    expected: &JvmBytes,
    child: &ClassFacts,
    bytes: &[u8],
    budget: &mut Budget,
) -> Result<Option<ProvedSealedChild>, StopReason> {
    budget
        .poll()
        .map_err(|error| stop_from_error(budget, error, None))?;
    charge(budget, CountedBudgetDimension::AnalysisSteps, 1, None)?;
    let inherits_base = match base.kind {
        SealedBaseKind::Interface => child
            .interfaces
            .iter()
            .any(|iface| iface.raw() == &base.internal_name),
        SealedBaseKind::Class | SealedBaseKind::AbstractClass => {
            child
                .super_class
                .as_ref()
                .map(|name| name.raw().0.as_slice())
                == Some(base.internal_name.0.as_slice())
        }
    };
    if !base.permitted.iter().any(|name| name == expected)
        || child.this_class.raw() != expected
        || !crate::facts::is_standard_classfile_at_least(
            child.major_version,
            child.minor_version,
            crate::facts::JAVA_17_MAJOR,
        )
        || child.access_flags & ACC_ANNOTATION != 0
        || !inherits_base
        || class_package_name(&child.this_class.raw().0)
            != class_package_name(&base.internal_name.0)
    {
        return Ok(None);
    }
    if child.attributes.iter().any(|shell| {
        !matches!(
            shell.name.raw().0.as_slice(),
            b"SourceFile"
                | b"InnerClasses"
                | b"NestHost"
                | b"NestMembers"
                | b"BootstrapMethods"
                | b"PermittedSubclasses"
                | b"Record"
                | b"Signature"
        )
    }) {
        return Ok(None);
    }
    let class_attributes =
        match attribute_facts(bytes, &child.attributes, &child.constant_pool, budget) {
            Ok(attributes) => attributes,
            Err(
                error @ (jarde_reader::error::Error::Cancelled { .. }
                | jarde_reader::error::Error::BudgetExceeded { .. }),
            ) => {
                return Err(stop_from_error(budget, error, None));
            }
            Err(_) => return Ok(None),
        };
    let mut nested_name = None;
    for row in &class_attributes.inner_classes {
        match cp_class_name(&child.constant_pool, row.class_index) {
            Ok(name) if name == *child.this_class.raw() => {
                let outer_matches = row.outer_class_index != 0
                    && cp_class_name(&child.constant_pool, row.outer_class_index)
                        .ok()
                        .is_some_and(|outer| outer == base.internal_name);
                let Some(inner_simple) = row
                    .inner_name
                    .as_ref()
                    .and_then(|raw| std::str::from_utf8(&raw.0).ok())
                else {
                    return Ok(None);
                };
                if !outer_matches
                    || !crate::names::is_java_identifier(inner_simple)
                    || undeclarable_type_identifier(SourceTarget::JAVA_17, inner_simple.as_bytes())
                        .is_some()
                {
                    return Ok(None);
                }
                nested_name = Some(format!("{}.{inner_simple}", base.simple_name));
            }
            Ok(_) => {}
            Err(_) => return Ok(None),
        }
    }
    let Some(standalone_name) = class_simple_name(&child.this_class.raw().0) else {
        return Ok(None);
    };
    if undeclarable_type_identifier(SourceTarget::JAVA_17, standalone_name.as_bytes()).is_some() {
        return Ok(None);
    }
    Ok(Some(ProvedSealedChild {
        internal_name: expected.clone(),
        standalone_name,
        nested_name,
    }))
}

/// Compatibility helper returning the standalone simple name of a proved sealed child.
pub fn prove_sealed_child(
    base: &ProvedSealedBase,
    expected: &JvmBytes,
    child: &ClassFacts,
    bytes: &[u8],
    budget: &mut Budget,
) -> Result<Option<String>, StopReason> {
    Ok(
        prove_sealed_child_detail(base, expected, child, bytes, budget)?
            .map(|proved| proved.standalone_name),
    )
}

/// Whether a physical Java 17+ class or interface can legally require a `non-sealed` modifier
/// (neither `final`, `enum`, `@interface`, nor itself carrying `PermittedSubclasses`).
pub fn is_non_sealed_candidate(
    major_version: u16,
    minor_version: u16,
    access_flags: u16,
    attributes: &[jarde_reader::classfile::AttributeShell],
) -> bool {
    crate::facts::is_standard_classfile_at_least(
        major_version,
        minor_version,
        crate::facts::JAVA_17_MAJOR,
    ) && access_flags & (ACC_FINAL | ACC_ENUM | ACC_ANNOTATION) == 0
        && !attributes
            .iter()
            .any(|shell| shell.name.raw().0 == b"PermittedSubclasses")
}

/// Proves whether a resolved direct parent class/interface is `sealed` and lists `child_internal`
/// in its `PermittedSubclasses` attribute.
pub fn parent_permits_child(
    parent_bytes: &[u8],
    parent_attributes: &[jarde_reader::classfile::AttributeShell],
    child_internal: &[u8],
    budget: &mut Budget,
) -> Result<bool, StopReason> {
    budget
        .poll()
        .map_err(|error| stop_from_error(budget, error, None))?;
    if !parent_attributes
        .iter()
        .any(|shell| shell.name.raw().0 == b"PermittedSubclasses")
    {
        return Ok(false);
    }
    let parent_facts = match jarde_reader::classfile::class_facts(parent_bytes, budget) {
        Ok(facts) => facts,
        Err(
            error @ (jarde_reader::error::Error::Cancelled { .. }
            | jarde_reader::error::Error::BudgetExceeded { .. }),
        ) => return Err(stop_from_error(budget, error, None)),
        Err(_) => return Ok(false),
    };
    let modern = match modern_facts(parent_bytes, &parent_facts, OutputLevel::Java8, budget) {
        Ok(modern) => modern,
        Err(
            error @ (jarde_reader::error::Error::Cancelled { .. }
            | jarde_reader::error::Error::BudgetExceeded { .. }),
        ) => return Err(stop_from_error(budget, error, None)),
        Err(_) => return Ok(false),
    };
    Ok(modern
        .permitted_subclasses
        .as_ref()
        .is_some_and(|list| list.permitted.iter().any(|name| name.0 == child_internal)))
}

/// The `sealed` declaration header a proved base regenerates to, without its body.
pub fn write_proved_sealed_declaration(
    base: &ProvedSealedBase,
    permitted_names: &[String],
) -> Option<String> {
    if permitted_names.is_empty() || permitted_names.len() != base.permitted.len() {
        return None;
    }
    let visibility = if base.access_flags & ACC_PUBLIC != 0 {
        "public "
    } else {
        ""
    };
    let kind = match base.kind {
        SealedBaseKind::Class => "sealed class",
        SealedBaseKind::AbstractClass => "sealed abstract class",
        SealedBaseKind::Interface => "sealed interface",
    };
    let mut header = format!("{visibility}{kind} {}", base.simple_name);
    if base.kind == SealedBaseKind::Interface {
        if !base.interfaces.is_empty() {
            header.push_str(" extends ");
            header.push_str(&base.interfaces.join(", "));
        }
    } else {
        if let Some(super_class) = &base.super_class {
            header.push_str(" extends ");
            header.push_str(super_class);
        }
        if !base.interfaces.is_empty() {
            header.push_str(" implements ");
            header.push_str(&base.interfaces.join(", "));
        }
    }
    header.push_str(" permits ");
    header.push_str(&permitted_names.join(", "));
    Some(header)
}

#[cfg(test)]
mod write_tests {
    use super::*;

    fn base() -> ProvedSealedBase {
        ProvedSealedBase {
            access_flags: ACC_PUBLIC,
            kind: SealedBaseKind::Class,
            internal_name: JvmBytes(b"probe7/Base".to_vec()),
            simple_name: "Base".to_string(),
            super_class: None,
            interfaces: Vec::new(),
            permitted: vec![
                JvmBytes(b"probe7/Alpha".to_vec()),
                JvmBytes(b"probe7/Beta".to_vec()),
            ],
        }
    }

    #[test]
    fn writes_the_complete_header_in_the_given_order_without_a_body() {
        let text =
            write_proved_sealed_declaration(&base(), &["Alpha".to_string(), "Beta".to_string()])
                .expect("the full bound list writes the header");
        assert_eq!(text, "public sealed class Base permits Alpha, Beta");
        assert!(!text.contains('{'), "no body is spelled: {text}");
        assert!(
            !text.contains("probe7/"),
            "the internal name is not written: {text}"
        );
        let reversed =
            write_proved_sealed_declaration(&base(), &["Beta".to_string(), "Alpha".to_string()])
                .expect("two names for two permitted classes");
        assert_eq!(reversed, "public sealed class Base permits Beta, Alpha");
    }

    #[test]
    fn an_empty_or_short_list_is_refused_not_partially_written() {
        assert!(
            write_proved_sealed_declaration(&base(), &[]).is_none(),
            "an empty list would spell an implicit `permits`"
        );
        assert!(
            write_proved_sealed_declaration(&base(), &["Alpha".to_string()]).is_none(),
            "a list shorter than the attribute omits a permitted class"
        );
    }
}
