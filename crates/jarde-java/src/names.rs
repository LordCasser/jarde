//! The naming decisions of the Java presentation (P3 3.1's minimal stable subset, landed here so
//! that 1.3's closed loop already writes legal text).
//!
//! # What the decision is and is not
//!
//! The layer below owns the *evidence*: a debug name out of `LocalVariableTable`/`MethodParameters`
//! when the class file has one, a resolution result, a descriptor. This module owns the *spelling*:
//! which text stands in for one local slot, and whether that text is the original name or an alias.
//!
//! Four rules, all of them deterministic — the same request produces the same names, which is what
//! makes a recovered artifact comparable across runs:
//!
//! 1. **No evidence is not a failure.** A body compiled with `-g:none` has no name for a slot at
//!    all. The slot still gets a name, derived from its ordinal (`arg0…`, `local0…`), because the
//!    alternative — an unnamed local, or a hard error — would drop a body Java can express.
//!    An invented name is *not* an alias: nothing was hidden, so it does not by itself move the
//!    syntax plane.
//! 2. **A name Java cannot spell becomes an alias, never an error.** Keywords, `true`/`false`/
//!    `null`, `const`/`goto`, an empty name, obfuscated names with characters outside the
//!    identifier grammar, and names starting with a digit all take [`alias_for`], which is a pure
//!    function of the raw spelling. The original stays as evidence; the text carries the alias. This
//!    is the case the P3 vocabulary records as `representation = Java` with `syntax_status =
//!    NotJava`: the presentation is Java, but it is not claimed to be a faithful spelling of a legal
//!    Java program.
//! 3. **Two variables never share one name.** A collision is resolved by slot order — and, inside
//!    one slot, by variable order — with a numeric suffix, so the mapping is a function of the
//!    table and not of hash order.
//! 4. **One slot can be several variables.** A compiler reuses one storage location for two
//!    variables whose scopes do not overlap, and the table's records say so: two ranges, two names.
//!    The produced text then has two variables with their own names, each declared where its own
//!    uses can see it — *not* one variable for the whole slot. Which uses belong to which variable
//!    is [`crate::reuse`]'s decision, taken from the same run's own SSA; this module only decides the
//!    spelling of the variables that decision states.
//!
//! One slot is neither named from evidence nor from an ordinal: local slot 0 of a member that is not
//! `static` holds the **receiver** (JVMS 4.10.1.9), which is written [`RECEIVER`] wherever the body
//! reads it, whatever the debug table states for that slot and whether or not it states anything at
//! all. A caller states that its member is one of those with
//! [`NameTable::build_with_receiver`], from the member's own `ACC_STATIC` fact — never from a name
//! the class file happens to carry.
//!
//! Identifier categories come from frozen Java 8 Character ranges. IdentifierIgnorable characters
//! are excluded because javac erases them, which could change physical identity or collapse two
//! source names. Local names may take deterministic aliases; class/type identities must have a
//! faithful spelling and cannot be repaired by inventing another class name.

use jarde_reader::model::{JvmBytes, decode_mutf8_cow};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
#[path = "identifier_ranges.rs"]
mod identifier_ranges;

/// Words Java does not accept as an identifier, including the literals and the two reserved words.
///
/// `_` is in the list because a single underscore is a keyword from Java 9 on; a recovered artifact
/// is Java 8 (the release this project targets), where `_` is legal but warned about — alias it
/// anyway, because a name that is legal in one release and illegal in the next is exactly the kind
/// of input this list exists to make deterministic.
pub const JAVA_KEYWORDS: &[&str] = &[
    "abstract",
    "assert",
    "boolean",
    "break",
    "byte",
    "case",
    "catch",
    "char",
    "class",
    "const",
    "continue",
    "default",
    "do",
    "double",
    "else",
    "enum",
    "extends",
    "false",
    "final",
    "finally",
    "float",
    "for",
    "goto",
    "if",
    "implements",
    "import",
    "instanceof",
    "int",
    "interface",
    "long",
    "native",
    "new",
    "null",
    "package",
    "private",
    "protected",
    "public",
    "return",
    "short",
    "static",
    "strictfp",
    "super",
    "switch",
    "synchronized",
    "this",
    "throw",
    "throws",
    "transient",
    "true",
    "try",
    "void",
    "volatile",
    "while",
    "_",
];

/// Compile-time keyword predicate matching the exact 54 entries of [`JAVA_KEYWORDS`].
pub(crate) fn is_java_keyword(text: &str) -> bool {
    matches!(
        text,
        "abstract"
            | "assert"
            | "boolean"
            | "break"
            | "byte"
            | "case"
            | "catch"
            | "char"
            | "class"
            | "const"
            | "continue"
            | "default"
            | "do"
            | "double"
            | "else"
            | "enum"
            | "extends"
            | "false"
            | "final"
            | "finally"
            | "float"
            | "for"
            | "goto"
            | "if"
            | "implements"
            | "import"
            | "instanceof"
            | "int"
            | "interface"
            | "long"
            | "native"
            | "new"
            | "null"
            | "package"
            | "private"
            | "protected"
            | "public"
            | "return"
            | "short"
            | "static"
            | "strictfp"
            | "super"
            | "switch"
            | "synchronized"
            | "this"
            | "throw"
            | "throws"
            | "transient"
            | "true"
            | "try"
            | "void"
            | "volatile"
            | "while"
            | "_"
    )
}

const ASCII_IDENT_START: u8 = 1 << 0;
const ASCII_IDENT_PART: u8 = 1 << 1;

const ASCII_IDENT_TABLE: [u8; 256] = {
    let mut table = [0u8; 256];
    let mut b = 0usize;
    while b < 128 {
        let byte = b as u8;
        let is_start = byte == b'$' || byte == b'_' || byte.is_ascii_alphabetic();
        let is_part = is_start || byte.is_ascii_digit();
        if is_start {
            table[b] |= ASCII_IDENT_START;
        }
        if is_part {
            table[b] |= ASCII_IDENT_PART;
        }
        b += 1;
    }
    table
};

/// Peel trailing `"[]"` array dimension suffixes in a backward byte loop without building a
/// pattern searcher.
pub(crate) fn peel_array_brackets(s: &str) -> (&str, usize) {
    let mut bytes = s.as_bytes();
    let mut count = 0usize;
    while let Some(rest) = bytes.strip_suffix(b"[]") {
        bytes = rest;
        count += 1;
    }
    (&s[..bytes.len()], count)
}

/// The text the receiver of a member's body is written as (JVMS 4.10.1.9).
///
/// Local slot 0 of a member that is not `static` holds the receiver, and the receiver is written as
/// the keyword in every position the body reads that slot in — a field read `this.f`, a call
/// `this.m()`, an argument `f(this)`. The spelling is a fact about the **slot** and not a name read
/// out of the class: a `LocalVariableTable` may call slot 0 `this`, `this$0`, `self` or nothing at
/// all, and the slot is the receiver under every one of those. It is the one spelling this module
/// writes that is a Java keyword, which is what makes it collision-free: no local or parameter a
/// body declares can carry it, because Java forbids declaring it.
pub const RECEIVER: &str = "this";

/// Whether a name is writable under this layer's Java 8 naming policy.
///
/// Character categories come from the frozen JDK 8 Character ranges, rather than Rust's newer
/// Alphabetic/Numeric approximation. IdentifierIgnorable characters remain refused: javac removes
/// them from identifiers, so writing them would lose raw JVM identity or hide a source collision.
/// The ASCII path and keyword/literal policy are unchanged, including aliasing a lone `_` for local
/// names. Class/type identities cannot be aliased; [`source_class_name`] admits `_` for the registered
/// Java 7/8 source targets where it is still a legal identifier.
pub fn is_java_identifier(text: &str) -> bool {
    let bytes = text.as_bytes();
    let Some(&first) = bytes.first() else {
        return false;
    };
    if first >= 0x80 {
        let mut characters = text.chars();
        let first_char = characters
            .next()
            .expect("non-empty text was established above");
        return identifier_ranges::contains(identifier_ranges::START, first_char)
            && characters
                .all(|character| identifier_ranges::contains(identifier_ranges::PART, character));
    }
    if ASCII_IDENT_TABLE[usize::from(first)] & ASCII_IDENT_START == 0 {
        return false;
    }
    for (i, &byte) in bytes.iter().enumerate().skip(1) {
        if byte >= 0x80 {
            return text[i..]
                .chars()
                .all(|character| identifier_ranges::contains(identifier_ranges::PART, character));
        }
        if ASCII_IDENT_TABLE[usize::from(byte)] & ASCII_IDENT_PART == 0 {
            return false;
        }
    }
    !is_java_keyword(text)
}

/// One faithful identifier from raw JVM MUTF-8. This never creates an alias or changes
/// a raw scope key. Invalid encoding, isolated surrogates and source-inexpressible names
/// have no spelling, including identifier-ignorable names that javac would erase.
pub fn source_identifier(raw: &[u8]) -> Option<String> {
    decode_mutf8_cow(raw)
        .filter(|name| is_java_identifier(name))
        .map(Cow::into_owned)
}

/// Faithful identifier positions for the registered Java 7/8 source targets.
/// Local aliases keep their conservative `is_java_identifier` policy.
pub(crate) fn is_source_identifier(text: &str) -> bool {
    text == "_" || is_java_identifier(text)
}

/// A declared type parameter or its scoped reference, without an alias or scope-key change.
/// Decode raw JVM MUTF-8 only at spelling; scope and erasure continue to use the raw bytes.
pub fn source_type_parameter_name(raw: &[u8]) -> Option<String> {
    decode_mutf8_cow(raw)
        .filter(|name| is_source_identifier(name))
        .map(Cow::into_owned)
}

/// The name the text writes for one raw member name, and whether it had to be changed.
///
/// The change is [`alias_for`]'s and it is deterministic: a raw name Java cannot spell (a method
/// named `foo-bar`) becomes the alias that function states, and the marker the caller writes says
/// which raw name that alias came from. `<init>` and `<clinit>` never reach this rule — they are
/// spelled as the declarations they are — and a name that is already an identifier is unchanged.
pub fn written_name(raw: &[u8]) -> (String, bool) {
    let text = decode_mutf8_cow(raw).unwrap_or_else(|| String::from_utf8_lossy(raw));
    if is_java_identifier(&text) {
        (text.into_owned(), false)
    } else {
        (alias_for(&text), true)
    }
}

/// A faithful method declaration or invocation name for the registered Java 7/8 targets.
/// Unlike local aliases, method references keep the legal lone underscore. No alias is
/// invented for a reference whose raw identity cannot be written as a Java identifier.
pub fn source_method_name(raw: &JvmBytes) -> Option<String> {
    decode_mutf8_cow(&raw.0)
        .filter(|name| is_source_identifier(name))
        .map(Cow::into_owned)
}

/// One method declaration's faithful spelling or the existing deterministic alias.
/// A reference may use this alias only after its declaration and all affected uses are
/// proved and renamed together; ordinary references require [`source_method_name`].
pub fn method_declaration_name(raw: &JvmBytes) -> (String, bool) {
    match decode_mutf8_cow(&raw.0) {
        Some(name) if is_source_identifier(&name) => (name.into_owned(), false),
        Some(name) => (alias_for(&name), true),
        None => {
            let text = String::from_utf8_lossy(&raw.0);
            (alias_for(&text), true)
        }
    }
}

/// The faithful Java spelling of one raw internal class name, keeping `$` as a binary-name
/// character. This states no nesting relation and never aliases an unspellable type identity.
/// A lone underscore is legal for the registered Java 7/8 targets, unlike this layer's more
/// conservative local-name alias policy. All segments must survive javac without ignored bytes.
pub fn source_class_name(raw: &JvmBytes) -> Option<String> {
    source_class_name_bytes(&raw.0)
}

pub(crate) fn source_class_name_bytes(raw: &[u8]) -> Option<String> {
    let name = decode_mutf8_cow(raw)?;
    if !name.split('/').all(is_source_identifier) {
        return None;
    }
    if !name.as_bytes().contains(&b'/') {
        return Some(name.into_owned());
    }
    let mut out = String::with_capacity(name.len());
    for (idx, segment) in name.split('/').enumerate() {
        if idx > 0 {
            out.push('.');
        }
        out.push_str(segment);
    }
    Some(out)
}

use jarde_reader::classfile::ResolvedInnerClass;

/// The same borrowed naming facts for declarations and metadata values in one source unit.
/// No reads, aliases, or inferred `$` boundaries are introduced here.
#[derive(Clone, Copy, Debug, Default)]
pub struct SourceClassNames<'a> {
    pub current_class: Option<&'a [u8]>,
    pub inner_classes: &'a [ResolvedInnerClass],
}

impl SourceClassNames<'_> {
    /// A named member path follows unique, physically matching raw rows. A missing row
    /// preserves a binary name (including a genuine top-level `$`); a stated but unusable
    /// row refuses the path. Every successful edge strictly shortens the raw class name.
    pub(crate) fn stated_path(&self, raw: &[u8]) -> Option<(String, Vec<u8>)> {
        let mut current = raw;
        let mut members = Vec::<Cow<'_, str>>::new();
        loop {
            let mut rows = self.inner_classes.iter().filter(|row| row.class == current);
            let row = rows.next();
            if row.is_none() || row.is_some_and(|row| row.outer_class.is_none()) {
                // Local/anonymous physical units have no named member edge to project.
                if rows.next().is_some() {
                    return None;
                }
                let mut path = source_class_name_bytes(current)?;
                for member in members.iter().rev() {
                    path.push('.');
                    path.push_str(member);
                }
                return Some((path, current.to_vec()));
            }
            let row = row?;
            if rows.next().is_some() {
                return None;
            }
            let outer = row.outer_class.as_deref()?;
            let inner = row.inner_name.as_ref()?;
            let member = decode_mutf8_cow(&inner.0)?;
            if !is_source_identifier(&member)
                || current.len() != outer.len() + 1 + inner.0.len()
                || !current.starts_with(outer)
                || current.get(outer.len()) != Some(&b'$')
                || &current[outer.len() + 1..] != inner.0.as_slice()
            {
                return None;
            }
            members.push(member);
            current = outer;
        }
    }

    pub fn class_name(&self, raw: &JvmBytes) -> Option<String> {
        let (path, root) = self.stated_path(&raw.0)?;
        // Own-family declarations still use their physical names until the existing fold
        // projection commits the whole family. External member names use the stated path.
        if self.current_class.is_some_and(|current| {
            current == root
                || self
                    .stated_path(current)
                    .is_some_and(|(_, own)| own == root)
        }) {
            source_class_name(raw)
        } else {
            Some(path)
        }
    }

    /// A descriptor already checked by the shared type parser has a faithful Unicode
    /// binary spelling. Re-encoding it preserves that name; only row-proved boundaries move.
    pub fn reference(&self, name: &str) -> Option<String> {
        let (element, suffix) = name
            .split_once("[]")
            .map_or((name, ""), |(element, _)| (element, &name[element.len()..]));
        if matches!(
            element,
            "void" | "boolean" | "byte" | "char" | "short" | "int" | "long" | "float" | "double"
        ) {
            return Some(name.to_owned());
        }
        let raw = JvmBytes::from_unicode(&element.replace('.', "/"));
        self.class_name(&raw).map(|path| format!("{path}{suffix}"))
    }
}

/// A non-empty raw JVM package path whose segments have faithful Java identifiers.
pub fn legal_package_name(raw: &[u8]) -> bool {
    let Some(package) = decode_mutf8_cow(raw) else {
        return false;
    };
    !package.is_empty()
        && package
            .split('/')
            .all(|segment| !segment.is_empty() && is_java_identifier(segment))
}

/// Returns the dot-separated Java module name if every segment is a valid Java identifier.
pub fn legal_module_name(raw: &[u8]) -> Option<String> {
    let name = decode_mutf8_cow(raw)?;
    (!name.is_empty()
        && name
            .split('.')
            .all(|segment| !segment.is_empty() && is_java_identifier(segment)))
    .then(|| name.into_owned())
}

#[cfg(test)]
mod source_class_path_tests {
    use super::*;

    fn member(class: &str, outer: &str, inner: &str) -> ResolvedInnerClass {
        ResolvedInnerClass {
            class: JvmBytes::from_unicode(class).0,
            outer_class: Some(JvmBytes::from_unicode(outer).0),
            inner_name: Some(JvmBytes::from_unicode(inner)),
            access_flags: 0x0009,
        }
    }

    #[test]
    fn member_boundaries_preserve_real_dollars_arrays_unicode_and_own_physical_units() {
        let rows = [
            member("p/Family$Top$Level", "p/Family$Top", "Level"),
            member(
                "p/Family$Top$Level$Node$Part",
                "p/Family$Top$Level",
                "Node$Part",
            ),
            member("p/𐐀Family$𐐀Node", "p/𐐀Family", "𐐀Node"),
        ];
        let names = SourceClassNames {
            current_class: Some(b"p/Client"),
            inner_classes: &rows,
        };
        assert_eq!(
            names
                .reference("p.Family$Top$Level$Node$Part[][]")
                .as_deref(),
            Some("p.Family$Top.Level.Node$Part[][]")
        );
        assert_eq!(
            names.reference("p.𐐀Family$𐐀Node").as_deref(),
            Some("p.𐐀Family.𐐀Node")
        );
        assert_eq!(
            names.reference("p.Named$Top").as_deref(),
            Some("p.Named$Top")
        );
        let own = SourceClassNames {
            current_class: Some(b"p/Family$Top"),
            ..names
        };
        assert_eq!(
            own.reference("p.Family$Top$Level$Node$Part").as_deref(),
            Some("p.Family$Top$Level$Node$Part")
        );
    }

    #[test]
    fn contradictory_member_rows_cannot_create_a_source_path() {
        let row = member("p/A$B", "p/A", "B");
        for rows in [
            vec![row.clone(), row.clone()],
            vec![member("p/A$B", "p/A", "C")],
            vec![member("p/A$B", "p/A$B", "B")],
            vec![member("p/A$B", "p/A", "bad-name")],
        ] {
            let names = SourceClassNames {
                current_class: Some(b"p/Client"),
                inner_classes: &rows,
            };
            assert_eq!(names.reference("p.A$B"), None);
        }
    }
}

/// Spell an exact row-stated binary reference through the shared raw naming context.
/// Already projected source types and names with no matching row retain their spelling;
/// a stated but contradictory row refuses instead of inventing a `$` boundary.
pub fn nested_member_reference_spelling<'n>(
    name: &'n str,
    context: SourceClassNames<'_>,
) -> Option<Cow<'n, str>> {
    if !name.contains('$') || context.current_class.is_none() {
        return Some(Cow::Borrowed(name));
    }
    let element = name.split_once("[]").map_or(name, |(element, _)| element);
    let raw = JvmBytes::from_unicode(&element.replace('.', "/"));
    // Only a named member row proposes a source nesting edge. Local/anonymous rows
    // (including a repeated physical target after a refused class projection) keep the
    // binary spelling; their presence alone is not a failed named-path proof.
    if !context
        .inner_classes
        .iter()
        .any(|row| row.class == raw.0 && row.outer_class.is_some() && row.inner_name.is_some())
    {
        return Some(Cow::Borrowed(name));
    }
    context.reference(name).map(Cow::Owned)
}

/// The deterministic alias of a raw name Java cannot spell.
///
/// The result is a function of `raw` alone, so two runs that read the same evidence write the same
/// text, and it is always a legal identifier that is not a keyword: an appended `_` cannot create a
/// keyword, because no keyword ends in one.
pub fn alias_for(raw: &str) -> String {
    let mut alias = String::with_capacity(raw.len() + 1);
    for (index, character) in raw.chars().enumerate() {
        let legal = if index == 0 {
            character == '_' || character == '$' || character.is_ascii_alphabetic()
        } else {
            character == '_' || character == '$' || character.is_ascii_alphanumeric()
        };
        alias.push(if legal { character } else { '_' });
    }
    if alias.is_empty() {
        alias.push_str("unnamed");
    }
    if is_java_keyword(&alias) {
        alias.push('_');
    }
    debug_assert!(
        is_java_identifier(&alias),
        "an alias is always spellable: {alias}"
    );
    alias
}

/// One name a `LocalVariableTable` states for one local slot over one range of bytecode (P3 3.1).
///
/// The record is **evidence**, never a decision: it states that slot `slot` carried a variable the
/// source called `name` over the bytecode range `[start_bci, end_bci)`. Two records for one slot are
/// exactly what a compiler that reuses a storage location for two variables in disjoint scopes
/// writes, and whether that becomes two variables in the produced text is [`crate::reuse`]'s
/// decision — taken from the slot's own uses — rather than this record's.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub struct DebugLocal {
    slot: u16,
    name: JvmBytes,
    range: Option<(u32, u32)>,
    descriptor: Option<Vec<u8>>,
    generic_signature: Option<Vec<u8>>,
}

impl DebugLocal {
    /// A record naming one slot over the bytecode range `[start_bci, end_bci)`.
    pub fn over(slot: u16, name: impl Into<String>, start_bci: u32, end_bci: u32) -> Self {
        Self::over_raw(
            slot,
            JvmBytes::from_unicode(&name.into()),
            start_bci,
            end_bci,
        )
    }

    /// A record retaining the reader's exact MUTF-8 name, before source spelling.
    pub fn over_raw(slot: u16, name: JvmBytes, start_bci: u32, end_bci: u32) -> Self {
        Self {
            slot,
            name,
            range: Some((start_bci, end_bci)),
            descriptor: None,
            generic_signature: None,
        }
    }

    /// A name for one slot with no range stated: what an entry point that was handed one name per
    /// slot states. A slot whose records all state no range is never split.
    pub fn named(slot: u16, name: impl Into<String>) -> Self {
        Self::named_raw(slot, JvmBytes::from_unicode(&name.into()))
    }

    /// The exact name of a slot with no bytecode range stated.
    pub fn named_raw(slot: u16, name: JvmBytes) -> Self {
        Self {
            slot,
            name,
            range: None,
            descriptor: None,
            generic_signature: None,
        }
    }

    /// Adds the exact LVT erasure and uniquely matched LVTT signature from one reader run.
    pub fn with_type_metadata(
        mut self,
        descriptor: impl Into<Vec<u8>>,
        generic_signature: impl Into<Vec<u8>>,
    ) -> Self {
        self.descriptor = Some(descriptor.into());
        self.generic_signature = Some(generic_signature.into());
        self
    }

    /// The slot the record names.
    pub fn slot(&self) -> u16 {
        self.slot
    }

    /// The exact MUTF-8 name stated by the record.
    pub fn name(&self) -> &JvmBytes {
        &self.name
    }

    /// The bytecode range the record covers, when it states one.
    pub fn range(&self) -> Option<(u32, u32)> {
        self.range
    }

    /// The LVT descriptor bytes when this record has a unique matched generic signature.
    pub fn descriptor(&self) -> Option<&[u8]> {
        self.descriptor.as_deref()
    }

    /// The raw LVTT Signature bytes when this record has a unique exact LVT match.
    pub fn generic_signature(&self) -> Option<&[u8]> {
        self.generic_signature.as_deref()
    }
}

/// One variable one local slot holds (P3 3.4).
///
/// A slot is **one** variable unless the debug table states that it carried two of them over
/// disjoint ranges: the compiler reused one storage location for two source variables whose scopes
/// do not overlap, and the presentation writes two variables with their own names and their own
/// declarations, exactly as the source did.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, serde::Serialize)]
pub struct LocalVariable {
    slot: u16,
    index: u16,
}

impl LocalVariable {
    /// Variable `index` of `slot`, in the order the run's evidence states them.
    pub fn new(slot: u16, index: u16) -> Self {
        Self { slot, index }
    }

    /// The variable a slot holds as a whole: the one index that exists for a slot the evidence does
    /// not split.
    pub fn whole(slot: u16) -> Self {
        Self::new(slot, 0)
    }

    /// The slot.
    pub fn slot(self) -> u16 {
        self.slot
    }

    /// Which of the slot's variables this is: `0` for a slot that is one variable.
    pub fn index(self) -> u16 {
        self.index
    }
}

/// What this run's evidence states about the variables one local slot holds (P3 3.4).
///
/// Produced by [`crate::reuse`] from the body's own records and uses, and read by [`NameTable`]:
/// naming is the *spelling* of the variables that decision states, and a slot this run could not
/// safely split is one unnamed variable rather than one of the two names it carries.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SlotEvidence {
    /// No variable of this slot has a name: the body states no record for it, or states records this
    /// run declined to split. The ordinal name is the deterministic fallback either way.
    Unnamed,
    /// One variable for the whole slot, named by the one record that covers it.
    Whole(JvmBytes),
    /// Several variables in one slot, with a debug name only where a record belongs to that
    /// variable. An inferred lifetime can precede the only LVT record for its slot.
    Split(Vec<Option<JvmBytes>>),
}

impl SlotEvidence {
    /// The raw name of each variable of this slot, in variable order, borrowed from the evidence:
    /// one `None` for a slot the evidence does not name at all. The walk reads one variable at a
    /// time and copies a name only once that variable's candidate has been paid for.
    fn vars(&self) -> impl Iterator<Item = Option<&JvmBytes>> {
        let (whole, split): (Option<&JvmBytes>, &[Option<JvmBytes>]) = match self {
            Self::Whole(name) => (Some(name), &[]),
            // A "split" with fewer than two variables states no split at all: the slot keeps the one
            // unnamed variable rather than a name that covers only part of it.
            Self::Split(names) if names.len() > 1 => (None, names.as_slice()),
            Self::Unnamed | Self::Split(_) => (None, &[]),
        };
        // Exactly one of the two is populated: a real split iterates its own names, and every other
        // shape is the one variable the slot is — the whole slot's name, or none.
        split
            .is_empty()
            .then_some(whole)
            .into_iter()
            .chain(split.iter().map(Option::as_ref))
    }
}

/// The name one local variable is written as, with the evidence it came from.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub struct RenderedName {
    text: String,
    raw: Option<JvmBytes>,
    aliased: Option<AliasReason>,
    variable: LocalVariable,
}

/// Why a raw name was not written as it stood.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AliasReason {
    /// The raw spelling is a keyword, a literal, or outside the identifier grammar.
    Unspellable,
    /// Another slot already took the spelling this one would have had.
    Collision,
}

impl RenderedName {
    /// The text the presentation writes.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The evidence this name came from, when the body had any.
    pub fn raw(&self) -> Option<&JvmBytes> {
        self.raw.as_ref()
    }

    /// Allocated bytes owned by this record's text and original name, excluding its frame.
    pub fn allocation_capacity(&self) -> usize {
        self.text
            .capacity()
            .saturating_add(self.raw.as_ref().map_or(0, |raw| raw.0.capacity()))
    }

    /// Why the text is not the raw spelling, when it is not.
    pub fn aliased(&self) -> Option<AliasReason> {
        self.aliased
    }

    /// The slot this name stands for.
    pub fn slot(&self) -> u16 {
        self.variable.slot()
    }

    /// Which of that slot's variables this name is: `0` unless the slot carries several.
    pub fn index(&self) -> u16 {
        self.variable.index()
    }

    /// The variable this name stands for.
    pub fn variable(&self) -> LocalVariable {
        self.variable
    }
}

/// The names of one method's local variables, decided in slot order.
///
/// Built from the declared parameter count (parameter slots are the first ones a body's locals
/// array holds), the number of slots the body has, and the evidence [`crate::reuse`] decided for
/// each slot. Slots above the ones the body states have no name at all: a node that writes one is
/// unrenderable evidence, and the callers of this table treat it as such instead of inventing a
/// spelling for it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NameTable {
    names: BTreeMap<LocalVariable, RenderedName>,
    reserved: BTreeSet<String>,
    aliased: usize,
    invented: usize,
}

impl NameTable {
    /// One row per variable of every slot, decided in slot order — and, inside one slot, in the
    /// order the evidence states its variables — so that collisions resolve deterministically.
    ///
    /// `parameters` is the number of parameter slots (the method's own arity in slots, `this`
    /// included for an instance method when the caller counted it that way), `slots` is how many
    /// local slots the body has, and `evidence` states what this run decided each slot holds. The
    /// table states a name for every variable of every slot the body has: it is the local slots the
    /// body's frames declare, not the debug names it happens to carry, that say which slots a
    /// recovered statement can mention.
    ///
    /// Slot 0 of this layout is a **parameter**, so this is the constructor for a `static` member —
    /// or for a caller that stated no member flags. A body whose slot 0 holds the receiver takes
    /// [`Self::build_with_receiver`] instead.
    pub fn build(parameters: u16, slots: u16, evidence: &[SlotEvidence]) -> Self {
        Self::decide(parameters, slots, evidence, false, &BTreeSet::new())
    }

    /// The same table for a body whose slot 0 holds the **receiver** (JVMS 4.10.1.9).
    ///
    /// Slot 0 is then written as [`RECEIVER`] wherever the body reads it, whatever the evidence
    /// states for the slot: a debug name that happens to be `this` must not be taken for a keyword
    /// to alias into `this_`, and a body with no debug table must get `this` rather than the ordinal
    /// name `arg0`. Which member takes a receiver is the caller's own fact — the member's
    /// `ACC_STATIC` bit, read from the member declaration the same run already holds — and this
    /// module is *told* the answer instead of reading a name or a slot ordinal to find it.
    ///
    /// Every other slot keeps the rules [`Self::build`] states for it.
    pub fn build_with_receiver(parameters: u16, slots: u16, evidence: &[SlotEvidence]) -> Self {
        Self::decide(parameters, slots, evidence, true, &BTreeSet::new())
    }

    /// The same naming walk with names already claimed by proven simple field writes. Those names
    /// are reserved before local evidence is considered, so a local cannot shadow a field that the
    /// emitter will write without a qualifier.
    #[cfg(test)]
    pub(crate) fn build_with_reserved(
        parameters: u16,
        slots: u16,
        evidence: &[SlotEvidence],
        reserved: &BTreeSet<String>,
    ) -> Self {
        Self::decide(parameters, slots, evidence, false, reserved)
    }

    /// Receiver variant of [`Self::build_with_reserved`].
    #[cfg(test)]
    pub(crate) fn build_with_receiver_and_reserved(
        parameters: u16,
        slots: u16,
        evidence: &[SlotEvidence],
        reserved: &BTreeSet<String>,
    ) -> Self {
        Self::decide(parameters, slots, evidence, true, reserved)
    }

    /// The one naming walk both constructors above state their input to, without a budget: the
    /// callback never stops, and the borrowed reserved set is copied once, here, for the walk to
    /// consume. A caller that owns the set and a budget states both to [`Self::decide_with`].
    fn decide(
        parameters: u16,
        slots: u16,
        evidence: &[SlotEvidence],
        receiver: bool,
        reserved: &BTreeSet<String>,
    ) -> Self {
        Self::decide_with(
            parameters,
            slots,
            evidence,
            receiver,
            reserved.clone(),
            || Ok::<(), ()>(()),
        )
        .expect("the non-budgeted naming walk cannot fail")
    }

    /// The same naming walk with one callback at every name candidate: before a variable's first
    /// spelling is produced and checked, and again before each `_2`, `_3`, … suffix a collision
    /// makes the walk try. Recovery paths that own a
    /// [`Budget`](jarde_reader::budget::Budget) use this hook so a body with many slots, or a long
    /// collision chain, is charged and cancellable inside the walk rather than only around its
    /// caller; a cancellation propagates as `Err` and no table comes back, never half of one.
    ///
    /// `reserved` is consumed, not copied: it becomes the table's reserved set exactly as the
    /// caller collected it, and the names this walk takes are kept in their own set beside it, so
    /// a candidate is one lookup in each and the reserved entries — already paid for where they
    /// were collected — are neither walked nor copied again.
    pub(crate) fn decide_with<E>(
        parameters: u16,
        slots: u16,
        evidence: &[SlotEvidence],
        receiver: bool,
        reserved: BTreeSet<String>,
        mut visit: impl FnMut() -> Result<(), E>,
    ) -> Result<Self, E> {
        let mut names = BTreeMap::new();
        let mut taken = BTreeSet::new();
        let mut aliased = 0;
        let mut invented = 0;
        let slots = slots
            .max(parameters)
            .max(u16::try_from(evidence.len()).unwrap_or(u16::MAX));
        for slot in 0..slots {
            // The receiver is the whole of slot 0: every variable the evidence states for that slot
            // is a read of the same instance, so none of them is spelled as the evidence names it.
            let receiver_slot = receiver && slot == 0;
            let unnamed = SlotEvidence::Unnamed;
            let vars = evidence
                .get(usize::from(slot))
                .map_or_else(|| unnamed.vars(), SlotEvidence::vars);
            for (index, raw) in vars.enumerate() {
                visit()?;
                let variable = LocalVariable::new(slot, u16::try_from(index).unwrap_or(u16::MAX));
                let (text, reason) = match (receiver_slot, raw) {
                    (true, _) => (RECEIVER.to_string(), None),
                    (false, None) => {
                        invented += 1;
                        (invented_name(slot, parameters), None)
                    }
                    (false, Some(raw)) => match decode_mutf8_cow(&raw.0) {
                        Some(text) if is_java_identifier(&text) => (text.into_owned(), None),
                        Some(text) => (alias_for(&text), Some(AliasReason::Unspellable)),
                        None => (
                            alias_for(&crate::facts::display_jvm_bytes(raw)),
                            Some(AliasReason::Unspellable),
                        ),
                    },
                };
                let (text, reason) = match taken.contains(&text) || reserved.contains(&text) {
                    false => (text, reason),
                    true => {
                        let mut suffix = 2u32;
                        loop {
                            visit()?;
                            let candidate = format!("{text}_{suffix}");
                            if !taken.contains(&candidate) && !reserved.contains(&candidate) {
                                break (candidate, Some(AliasReason::Collision));
                            }
                            suffix += 1;
                        }
                    }
                };
                if reason.is_some() {
                    aliased += 1;
                }
                taken.insert(text.clone());
                names.insert(
                    variable,
                    RenderedName {
                        text,
                        raw: raw.cloned(),
                        aliased: reason,
                        variable,
                    },
                );
            }
        }
        Ok(Self {
            names,
            reserved,
            aliased,
            invented,
        })
    }

    /// The name of one variable, when the table states one.
    pub fn name(&self, variable: LocalVariable) -> Option<&RenderedName> {
        self.names.get(&variable)
    }

    /// The name of a slot that is **one** variable; `None` when the slot carries several, because
    /// none of them is a name for the whole of it.
    pub fn whole(&self, slot: u16) -> Option<&RenderedName> {
        if self.names.contains_key(&LocalVariable::new(slot, 1)) {
            return None;
        }
        self.names.get(&LocalVariable::whole(slot))
    }

    /// The first spelling of the form `base`, `base_`, `base__`, … that no local of this body
    /// already carries and that Java accepts as an identifier.
    ///
    /// A name a *shape* invents for something that is not one of the body's slots — a lambda's
    /// parameters (P3 2.1) — has to differ from every name the locals were given, because JLS 6.4
    /// forbids a lambda parameter that shadows an enclosing local. The search is deterministic and
    /// independent of the order the slots were named in: one candidate order, first free one wins.
    /// The base itself is checked like every other candidate, so a caller whose base is a keyword or
    /// an unspellable spelling gets the same treatment a debug name would.
    pub fn free_name(&self, base: &str) -> String {
        self.free_name_with(base, || Ok::<(), ()>(()))
            .expect("the non-budgeted name walk cannot fail")
    }

    /// The same deterministic search with one callback at every bounded unit of work: each
    /// reserved/local spelling copied into the temporary set, and each candidate checked before
    /// it is accepted or extended. Recovery paths that own a [`Budget`](jarde_reader::budget::Budget)
    /// use this hook so a large collision set is charged and cancellable inside the name walk,
    /// rather than only once around the caller's suffix loop.
    pub(crate) fn free_name_with<E>(
        &self,
        base: &str,
        mut visit: impl FnMut() -> Result<(), E>,
    ) -> Result<String, E> {
        let taken: BTreeSet<&str> = self
            .reserved
            .iter()
            .map(|name| {
                visit()?;
                Ok(name.as_str())
            })
            .collect::<Result<_, E>>()?;
        let mut taken = taken;
        for name in self.names.values() {
            visit()?;
            taken.insert(name.text.as_str());
        }
        let mut candidate = base.to_string();
        loop {
            visit()?;
            if !taken.contains(candidate.as_str()) && is_java_identifier(&candidate) {
                return Ok(candidate);
            }
            candidate.push('_');
        }
    }

    /// The text of one variable's name, when the table states one.
    pub fn text(&self, variable: LocalVariable) -> Option<&str> {
        self.names.get(&variable).map(RenderedName::text)
    }

    /// How many variables could not be written as their evidence spelled them.
    pub fn aliased(&self) -> usize {
        self.aliased
    }

    /// How many variables had no evidence at all and got an ordinal name.
    pub fn invented(&self) -> usize {
        self.invented
    }

    /// Whether any variable's text differs from the spelling its evidence carried.
    ///
    /// This is the one bit the syntax plane reads: an alias means the produced text is not claimed
    /// to spell the input faithfully, whether or not it is legal Java.
    pub fn any_aliased(&self) -> bool {
        self.aliased > 0
    }

    /// Every name the table decided, in slot and variable order.
    pub fn names(&self) -> impl Iterator<Item = &RenderedName> {
        self.names.values()
    }
}

/// The name of a slot no evidence names: parameters first, then the locals above them.
fn invented_name(slot: u16, parameters: u16) -> String {
    if slot < parameters {
        format!("arg{slot}")
    } else {
        format!("local{slot}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jarde_reader::budget::{Budget, Limits};

    fn rows() -> Vec<ResolvedInnerClass> {
        [
            ("p/Outer$Node$Part", "p/Outer", "Node$Part"),
            ("p/Family$Top$Node$Part", "p/Family$Top", "Node$Part"),
        ]
        .into_iter()
        .map(|(class, outer, inner)| ResolvedInnerClass {
            class: JvmBytes::from_unicode(class).0,
            outer_class: Some(JvmBytes::from_unicode(outer).0),
            inner_name: Some(JvmBytes::from_unicode(inner)),
            access_flags: 9,
        })
        .collect()
    }

    #[test]
    fn local_and_anonymous_rows_preserve_physical_names_without_proposing_a_member_edge() {
        let class = b"p/Host$1".to_vec();
        for (outer_class, inner_name) in [
            (None, None),
            (None, Some(JvmBytes(b"Local".to_vec()))),
            (Some(b"p/Host".to_vec()), None),
        ] {
            let row = ResolvedInnerClass {
                class: class.clone(),
                outer_class,
                inner_name,
                access_flags: 0,
            };
            let rows = [row.clone(), row];
            let names = SourceClassNames {
                current_class: Some(b"p/Host"),
                inner_classes: &rows,
            };
            assert_eq!(
                nested_member_reference_spelling("p.Host$1", names).as_deref(),
                Some("p.Host$1")
            );
        }
        let rows = [
            ResolvedInnerClass {
                class: b"p/Host$Node".to_vec(),
                outer_class: None,
                inner_name: None,
                access_flags: 0,
            },
            ResolvedInnerClass {
                class: b"p/Host$Node".to_vec(),
                outer_class: Some(b"p/Host".to_vec()),
                inner_name: Some(JvmBytes(b"Node".to_vec())),
                access_flags: 9,
            },
        ];
        let names = SourceClassNames {
            current_class: Some(b"p/Client"),
            inner_classes: &rows,
        };
        assert_eq!(nested_member_reference_spelling("p.Host$Node", names), None);
    }

    #[test]
    fn cross_class_nested_references_use_complete_row_boundaries() {
        let rows = rows();
        let context = SourceClassNames {
            current_class: Some(b"p/Client"),
            inner_classes: &rows,
        };
        assert_eq!(
            nested_member_reference_spelling("p.Outer$Node$Part[]", context).as_deref(),
            Some("p.Outer.Node$Part[]")
        );
        assert_eq!(
            nested_member_reference_spelling("p.Family$Top$Node$Part", context).as_deref(),
            Some("p.Family$Top.Node$Part")
        );
        let own = SourceClassNames {
            current_class: Some(b"p/Family$Top"),
            ..context
        };
        assert_eq!(
            nested_member_reference_spelling("p.Family$Top$Node$Part", own).as_deref(),
            Some("p.Family$Top$Node$Part")
        );
    }

    #[test]
    fn names_without_row_evidence_or_already_projected_types_stay_verbatim() {
        let rows = rows();
        let context = SourceClassNames {
            current_class: Some(b"p/Client"),
            inner_classes: &rows,
        };
        for name in [
            "java.util.List",
            "p.Named$Top",
            "Outer$1Local",
            "p.Outer.Node$Part<T>",
            "int",
        ] {
            assert_eq!(
                nested_member_reference_spelling(name, context).as_deref(),
                Some(name)
            );
        }
        assert_eq!(
            nested_member_reference_spelling("p.Outer$Node$Part", SourceClassNames::default())
                .as_deref(),
            Some("p.Outer$Node$Part")
        );
    }

    #[test]
    fn contradictory_stated_body_paths_refuse_instead_of_guessing() {
        let mut rows = rows();
        rows.push(rows[0].clone());
        let context = SourceClassNames {
            current_class: Some(b"p/Client"),
            inner_classes: &rows,
        };
        assert_eq!(
            nested_member_reference_spelling("p.Outer$Node$Part", context),
            None
        );
    }

    #[test]
    fn a_keyword_becomes_a_deterministic_alias_and_never_an_error() {
        assert_eq!(alias_for("int"), "int_");
        assert_eq!(alias_for("int"), alias_for("int"), "pure in the spelling");
        assert_eq!(alias_for(""), "unnamed");
        assert_eq!(alias_for("1x"), "_x");
        assert_eq!(alias_for("a.b"), "a_b");
        assert_eq!(
            alias_for("😀"),
            "__",
            "a `_` is itself a keyword, so the alias gets a second"
        );
        assert!(is_java_identifier(&alias_for("while")));
        assert!(!is_java_identifier("while"));
        assert!(!is_java_identifier("true"));
        assert!(is_java_identifier("$value_2"));
    }

    /// The identifier table of change `recover-unicode-identifiers`, as the two halves it is: the
    /// ASCII table every corpus before that change was written with, and the JLS reading of the
    /// Unicode properties beside it.
    ///
    /// The contrast is the point of the change being one predicate and not two sources: the same
    /// function the declaration path asks (`written_name` in the presentation) and the reference
    /// path asks (the naming table), so the spellings of one name cannot disagree any more.
    #[test]
    fn the_identifier_table_is_javas_beside_a_byte_identical_ascii_half() {
        // The ASCII half, exactly as every revision before this one decided it.
        for accepted in [
            "a", "A", "$value_2", "_x", "变量", "a变量", "_变量", "变量1",
        ] {
            assert!(is_java_identifier(accepted), "{accepted} is an identifier");
        }
        for refused in [
            "", "1x", "a-b", "a.b", "a/b", "a b", "int", "while", "true", "null", "_", "goto",
        ] {
            assert!(!is_java_identifier(refused), "{refused} is not one");
        }
        // Java 8 accepts currency starts and combining parts, but not Numeric(No), a combining
        // start, or an ignorable character that javac would remove from the physical identifier.
        assert!(is_java_identifier("café"));
        assert!(is_java_identifier("€Box"));
        assert!(is_java_identifier("x\u{0301}"));
        assert!(!is_java_identifier("x²"));
        assert!(!is_java_identifier("\u{0903}Box"));
        assert!(!is_java_identifier("a\u{200b}b"));
        assert!(is_java_identifier("变量"));
        assert!(is_java_identifier("内部类"));
        assert!(is_java_identifier("方法2"));
        assert!(is_java_identifier("x١٢٣"), "a decimal digit is a part");
        assert!(!is_java_identifier("变量。"), "U+3002 is punctuation");
        assert!(!is_java_identifier("变量·量"), "U+00B7 is punctuation");
        assert!(!is_java_identifier("3变量"), "a digit starts no identifier");
        assert!(!is_java_identifier("١٢٣x"), "not even a decimal one");
        assert!(!is_java_identifier("😀"));
        // The alias generator itself is byte-wise unchanged: a name it is still handed (the
        // punctuation one above) aliases exactly as ASCII-only revisions aliased it.
        assert_eq!(alias_for("变量。"), "___");
        assert_eq!(
            alias_for("😀"),
            "__",
            "the `_` keyword eats the second underscore"
        );
        assert_eq!(
            alias_for("变量。"),
            alias_for("变量。"),
            "pure in the spelling"
        );
    }

    #[test]
    fn raw_names_are_decoded_only_for_spelling_and_keep_exact_alias_evidence() {
        let raw = [
            JvmBytes::from_unicode("𐐀"),
            JvmBytes(vec![0xed, 0xa0, 0x81]),
            JvmBytes(vec![0xed, 0xa0, 0x82]),
            JvmBytes::from_unicode("�"),
            JvmBytes::from_unicode("class"),
            JvmBytes::from_unicode("class_"),
        ];
        let evidence = raw
            .iter()
            .cloned()
            .map(SlotEvidence::Whole)
            .collect::<Vec<_>>();
        let table = NameTable::build(0, 6, &evidence);
        assert_eq!(table.whole(0).unwrap().text(), "𐐀");
        let mut written = BTreeSet::new();
        for (slot, raw) in raw.iter().enumerate() {
            let name = table.whole(slot as u16).unwrap();
            assert_eq!(name.raw(), Some(raw));
            assert!(is_java_identifier(name.text()));
            assert!(written.insert(name.text()));
            let value = serde_json::to_value(name).unwrap();
            assert_eq!(value["raw"], serde_json::to_value(raw).unwrap());
        }
        assert_eq!(
            table.whole(5).unwrap().aliased(),
            Some(AliasReason::Collision)
        );
    }

    #[test]
    fn no_debug_evidence_still_names_every_slot_deterministically() {
        let table = NameTable::build(2, 4, &[]);
        assert_eq!(table.text(LocalVariable::whole(0)), Some("arg0"));
        assert_eq!(table.text(LocalVariable::whole(1)), Some("arg1"));
        assert_eq!(table.text(LocalVariable::whole(2)), Some("local2"));
        assert_eq!(table.text(LocalVariable::whole(3)), Some("local3"));
        assert_eq!(
            table.text(LocalVariable::whole(4)),
            None,
            "a slot the body does not have has no name"
        );
        assert_eq!(table.invented(), 4);
        assert!(!table.any_aliased(), "an invented name hides nothing");
        assert_eq!(
            NameTable::build(2, 4, &[]),
            table,
            "the same evidence, the same table"
        );
    }

    #[test]
    fn the_receiver_is_spelled_by_its_identity_and_not_by_the_name_the_table_states() {
        // A `LocalVariableTable` that names slot 0 `this` — what javac writes for an instance
        // member — is not a name to alias: the slot is the receiver (JVMS 4.10.1.9) and the keyword
        // is how it is written. The evidence stays readable as evidence.
        let named = NameTable::build_with_receiver(
            3,
            3,
            &[
                SlotEvidence::Whole(JvmBytes::from_unicode("this")),
                SlotEvidence::Whole(JvmBytes::from_unicode("left")),
                SlotEvidence::Whole(JvmBytes::from_unicode("right")),
            ],
        );
        let receiver = LocalVariable::whole(0);
        assert_eq!(named.text(receiver), Some(RECEIVER));
        assert_eq!(
            named.name(receiver).and_then(RenderedName::raw),
            Some(&JvmBytes::from_unicode("this")),
            "the record still states what the table said"
        );
        assert_eq!(
            named.name(receiver).and_then(RenderedName::aliased),
            None,
            "the receiver is not an alias of the name it was given"
        );
        assert!(!named.any_aliased());
        assert_eq!(named.invented(), 0);
        // Every other slot keeps the rule it had.
        assert_eq!(named.text(LocalVariable::whole(1)), Some("left"));
        assert_eq!(named.text(LocalVariable::whole(2)), Some("right"));

        // The spelling does not come from the table at all: `this$0`, `self` and no record at all
        // are one spelling.
        for evidence in [
            SlotEvidence::Whole(JvmBytes::from_unicode("this$0")),
            SlotEvidence::Whole(JvmBytes::from_unicode("self")),
            SlotEvidence::Unnamed,
        ] {
            let table = NameTable::build_with_receiver(2, 2, &[evidence, SlotEvidence::Unnamed]);
            assert_eq!(table.text(receiver), Some(RECEIVER));
            assert_eq!(
                table.text(LocalVariable::whole(1)),
                Some("arg1"),
                "the parameter above the receiver keeps the ordinal rule"
            );
            assert_eq!(
                table.invented(),
                1,
                "only the parameter without evidence was named by its ordinal"
            );
            assert!(!table.any_aliased());
        }
    }

    #[test]
    fn a_static_members_slot_zero_is_a_parameter_and_keeps_its_own_naming() {
        // The counterexample: slot 0 of a `static` member is its first parameter (or a local), so
        // the ordinal rule and the keyword alias apply to it exactly as to every other slot — the
        // receiver spelling is not a decoration of slot 0.
        let unnamed = NameTable::build(1, 2, &[]);
        assert_eq!(unnamed.text(LocalVariable::whole(0)), Some("arg0"));
        assert_ne!(unnamed.text(LocalVariable::whole(0)), Some(RECEIVER));

        let named = NameTable::build(2, 2, &[SlotEvidence::Whole(JvmBytes::from_unicode("seed"))]);
        assert_eq!(named.text(LocalVariable::whole(0)), Some("seed"));
        assert_eq!(named.text(LocalVariable::whole(1)), Some("arg1"));

        // A debug table that names a `static` method's slot 0 `this` states a name Java cannot
        // spell, and it takes the alias path it took before: the fact that decides the receiver is
        // the member's own `ACC_STATIC`, never the name in front of it.
        let aliased =
            NameTable::build(1, 1, &[SlotEvidence::Whole(JvmBytes::from_unicode("this"))]);
        assert_eq!(aliased.text(LocalVariable::whole(0)), Some("this_"));
        assert_eq!(aliased.aliased(), 1);
        assert!(aliased.any_aliased());
    }

    #[test]
    fn evidence_wins_where_it_exists_and_aliases_where_it_cannot_be_written() {
        let evidence = vec![
            SlotEvidence::Whole(JvmBytes::from_unicode("int")),
            SlotEvidence::Unnamed,
            SlotEvidence::Whole(JvmBytes::from_unicode("count")),
        ];
        let table = NameTable::build(1, 3, &evidence);
        let first = LocalVariable::whole(0);
        assert_eq!(
            table.name(first).and_then(RenderedName::raw),
            Some(&JvmBytes::from_unicode("int"))
        );
        assert_eq!(table.text(first), Some("int_"));
        assert_eq!(
            table.name(first).and_then(RenderedName::aliased),
            Some(AliasReason::Unspellable)
        );
        assert_eq!(
            table.text(LocalVariable::whole(1)),
            Some("local1"),
            "the slot without evidence"
        );
        assert_eq!(table.text(LocalVariable::whole(2)), Some("count"));
        assert_eq!(table.aliased(), 1);
        assert!(table.any_aliased());
    }

    #[test]
    fn a_collision_resolves_by_slot_order_and_is_an_alias() {
        let evidence = vec![
            SlotEvidence::Whole(JvmBytes::from_unicode("value")),
            SlotEvidence::Whole(JvmBytes::from_unicode("value")),
        ];
        let table = NameTable::build(0, 2, &evidence);
        assert_eq!(table.text(LocalVariable::whole(0)), Some("value"));
        assert_eq!(table.text(LocalVariable::whole(1)), Some("value_2"));
        assert_eq!(
            table
                .name(LocalVariable::whole(1))
                .and_then(RenderedName::aliased),
            Some(AliasReason::Collision)
        );
        assert_eq!(table.aliased(), 1);
    }

    #[test]
    fn proven_field_names_are_reserved_for_locals_and_free_names() {
        let reserved = ["local0", "local0_2"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        let table = NameTable::build_with_reserved(0, 1, &[], &reserved);
        assert_eq!(table.text(LocalVariable::whole(0)), Some("local0_3"));
        assert_eq!(table.free_name("local0"), "local0_");
        assert_eq!(table.free_name("local0_2"), "local0_2_");
    }

    #[test]
    fn free_name_with_visits_every_reserved_local_and_candidate() {
        let reserved = ["local0", "local0_2"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        let table = NameTable::build_with_reserved(0, 1, &[], &reserved);
        let mut visits = 0;
        let name = table
            .free_name_with("local0", || {
                visits += 1;
                Ok::<(), ()>(())
            })
            .expect("the test callback never stops");
        assert_eq!(name, "local0_");
        assert_eq!(visits, 5, "two reserved, one local, and two candidates");

        let mut stopped_at = 0;
        let result = table.free_name_with("local0", || {
            stopped_at += 1;
            if stopped_at == 3 {
                Err("cancelled")
            } else {
                Ok(())
            }
        });
        assert_eq!(result, Err("cancelled"));
        assert_eq!(
            stopped_at, 3,
            "the callback stops the name walk before a candidate"
        );
    }

    /// The budgeted walk is the same decision with one charge per candidate: each variable's first
    /// spelling, then each `_2`, `_3`, … suffix a collision tries. Here a generated ordinal, a debug
    /// name and a split variable's repeated name all collide — two of them with the reserved
    /// `arg0`/`arg0_2` — so the charge count is the walk's exact work (the reserved entries are not
    /// candidates), and a stop at any charge returns the error with no table.
    #[test]
    fn decide_with_charges_each_candidate_once_and_stops_before_a_table() {
        let reserved = ["arg0", "arg0_2"]
            .into_iter()
            .map(str::to_owned)
            .collect::<BTreeSet<_>>();
        let evidence = [
            // A generated ordinal: `arg0` and `arg0_2` are reserved, so the slot takes `arg0_3`.
            SlotEvidence::Unnamed,
            // A debug name: reserved twice over, and then taken by the generated `arg0_3`.
            SlotEvidence::Whole(JvmBytes::from_unicode("arg0")),
            // A split slot: one named variable and one generated ordinal.
            SlotEvidence::Split(vec![Some(JvmBytes::from_unicode("c")), None]),
            // A repeated debug name inside one split takes the suffix by variable order.
            SlotEvidence::Split(vec![
                Some(JvmBytes::from_unicode("value")),
                Some(JvmBytes::from_unicode("value")),
            ]),
        ];
        // The candidates in order: `arg0`, `arg0_2`, `arg0_3` · `arg0`, `arg0_2`, `arg0_3`, `arg0_4`
        // · `c`, `local2` · `value`, `value`, `value_2` — six variables and six suffixes.
        let mut visits = 0;
        let table = NameTable::decide_with(2, 4, &evidence, false, reserved.clone(), || {
            visits += 1;
            Ok::<(), ()>(())
        })
        .expect("the counting callback never stops");
        assert_eq!(
            visits, 12,
            "one charge per candidate and none for the reserved entries"
        );
        assert_eq!(
            table,
            NameTable::build_with_reserved(2, 4, &evidence, &reserved),
            "the budgeted walk decides the non-budgeted table"
        );
        let decided = table
            .names()
            .map(|name| (name.text(), name.aliased()))
            .collect::<Vec<_>>();
        assert_eq!(
            decided,
            [
                ("arg0_3", Some(AliasReason::Collision)),
                ("arg0_4", Some(AliasReason::Collision)),
                ("c", None),
                ("local2", None),
                ("value", None),
                ("value_2", Some(AliasReason::Collision)),
            ],
            "slot then variable order, suffixes from 2, Collision wherever the text moved"
        );
        assert_eq!(
            table
                .name(LocalVariable::whole(1))
                .and_then(RenderedName::raw),
            Some(&JvmBytes::from_unicode("arg0")),
            "the raw is the first debug name, not the suffixed text"
        );
        assert_eq!(
            table
                .name(LocalVariable::new(3, 1))
                .and_then(RenderedName::raw),
            Some(&JvmBytes::from_unicode("value"))
        );
        assert_eq!(table.invented(), 2);
        assert_eq!(table.aliased(), 3);

        // A stop at the sixth charge — slot 1's third candidate, before `arg0_3` is produced —
        // comes back as the error itself after exactly six charges, and no table with it.
        let mut visits = 0usize;
        let stopped = NameTable::decide_with(2, 4, &evidence, false, reserved.clone(), || {
            visits += 1;
            if visits < 6 { Ok(()) } else { Err(visits) }
        });
        assert_eq!(stopped, Err(6));
        assert_eq!(visits, 6, "the walk stops at the charge that refused");

        // The same rejection through the production budget vocabulary is an IrItems stop with no
        // BCI: a method's slot names have no unique instruction owner.
        let mut budget = Budget::new(Limits {
            ir_items: 5,
            elapsed_millis: u64::MAX,
            ..Limits::default()
        });
        let stopped = NameTable::decide_with(2, 4, &evidence, false, reserved.clone(), || {
            crate::stop::poll(&budget, None)?;
            crate::stop::charge(
                &mut budget,
                jarde_reader::budget::CountedBudgetDimension::IrItems,
                1,
                None,
            )
        });
        assert!(matches!(
            stopped,
            Err(crate::stop::StopReason::Budget {
                dimension: jarde_reader::budget::BudgetDimension::IrItems,
                limit: 5,
                consumed: 5,
                requested: 1,
                at: None,
                ..
            })
        ));
        assert_eq!(budget.usage().ir_items, 5);

        // The receiver rule is the same walk's: slot 0 is `this` on one charge whatever its
        // evidence, and every other slot keeps the decision above — with slot 1's chain one
        // candidate shorter, since no generated name took `arg0_3`.
        let mut visits = 0;
        let named = NameTable::decide_with(2, 4, &evidence, true, reserved.clone(), || {
            visits += 1;
            Ok::<(), ()>(())
        })
        .expect("the counting callback never stops");
        assert_eq!(visits, 9);
        assert_eq!(
            named,
            NameTable::build_with_receiver_and_reserved(2, 4, &evidence, &reserved)
        );
        let decided = named
            .names()
            .map(|name| (name.text(), name.aliased()))
            .collect::<Vec<_>>();
        assert_eq!(
            decided,
            [
                (RECEIVER, None),
                ("arg0_3", Some(AliasReason::Collision)),
                ("c", None),
                ("local2", None),
                ("value", None),
                ("value_2", Some(AliasReason::Collision)),
            ]
        );
    }

    #[test]
    fn one_slot_can_hold_two_variables_and_each_takes_its_own_name() {
        // P3 3.4's `Slot reuse across ranges`: slot 1 carries `c` over one range and `d` over
        // another, so the table states two names for that one slot — and neither is a name for the
        // whole of it, which is what `whole` answers.
        let evidence = vec![
            SlotEvidence::Whole(JvmBytes::from_unicode("arg0")),
            SlotEvidence::Split(vec![
                Some(JvmBytes::from_unicode("c")),
                Some(JvmBytes::from_unicode("d")),
            ]),
        ];
        let table = NameTable::build(1, 2, &evidence);
        assert_eq!(table.text(LocalVariable::new(1, 0)), Some("c"));
        assert_eq!(table.text(LocalVariable::new(1, 1)), Some("d"));
        assert_eq!(table.text(LocalVariable::new(1, 2)), None, "no third one");
        assert_eq!(
            table.whole(1).map(RenderedName::text),
            None,
            "neither name is the whole slot's"
        );
        assert_eq!(table.whole(0).map(RenderedName::text), Some("arg0"));
        assert_eq!(table.invented(), 0, "both names came from the evidence");
        assert!(!table.any_aliased());

        // A split variable whose raw spelling is unspellable, or whose text another variable already
        // took, is aliased by exactly the rules a whole slot's name is: the split adds variables, it
        // does not weaken the guarantees about the text.
        let aliased = NameTable::build(
            1,
            2,
            &[
                SlotEvidence::Whole(JvmBytes::from_unicode("c")),
                SlotEvidence::Split(vec![
                    Some(JvmBytes::from_unicode("int")),
                    Some(JvmBytes::from_unicode("c")),
                ]),
            ],
        );
        assert_eq!(aliased.text(LocalVariable::new(1, 0)), Some("int_"));
        assert_eq!(
            aliased.text(LocalVariable::new(1, 1)),
            Some("c_2"),
            "the alias of `int` is `int_`, and `c` was already taken by slot 0"
        );
        assert_eq!(aliased.aliased(), 2);
        assert!(aliased.any_aliased());
    }

    #[test]
    fn repeated_raw_names_in_a_split_use_the_existing_collision_suffix() {
        let table = NameTable::build(
            0,
            6,
            &[
                SlotEvidence::Unnamed,
                SlotEvidence::Unnamed,
                SlotEvidence::Unnamed,
                SlotEvidence::Unnamed,
                SlotEvidence::Unnamed,
                SlotEvidence::Split(vec![
                    Some(JvmBytes::from_unicode("value")),
                    Some(JvmBytes::from_unicode("value")),
                ]),
            ],
        );
        let first = LocalVariable::new(5, 0);
        let second = LocalVariable::new(5, 1);
        assert_eq!(table.text(first), Some("value"));
        assert_eq!(table.text(second), Some("value_2"));
        assert_eq!(
            table.name(first).and_then(RenderedName::raw),
            Some(&JvmBytes::from_unicode("value"))
        );
        assert_eq!(
            table.name(second).and_then(RenderedName::raw),
            Some(&JvmBytes::from_unicode("value"))
        );
        assert_eq!(
            table.name(second).and_then(RenderedName::aliased),
            Some(AliasReason::Collision)
        );
    }

    #[test]
    fn a_table_that_states_no_split_still_states_one_variable() {
        // The two shapes a "split" that is not one takes: fewer than two names states nothing about
        // the slot, and the slot keeps the one ordinal-named variable it had (P3 3.4 declines to
        // split rather than pick one of the names it cannot place).
        for evidence in [
            SlotEvidence::Unnamed,
            SlotEvidence::Split(Vec::new()),
            SlotEvidence::Split(vec![Some(JvmBytes::from_unicode("only"))]),
        ] {
            let table = NameTable::build(
                1,
                2,
                &[SlotEvidence::Whole(JvmBytes::from_unicode("b")), evidence],
            );
            assert_eq!(table.text(LocalVariable::whole(1)), Some("local1"));
            assert_eq!(table.text(LocalVariable::new(1, 1)), None);
            assert_eq!(table.invented(), 1);
        }
    }
}

#[cfg(test)]
mod raw_source_identifier_tests {
    use super::*;

    #[test]
    fn source_identifiers_decode_canonical_mutf8_without_aliasing() {
        for name in ["T", "汉", "𐐀T", "$T"] {
            let raw = JvmBytes::from_unicode(name);
            assert_eq!(source_identifier(&raw.0).as_deref(), Some(name));
            assert_eq!(source_type_parameter_name(&raw.0).as_deref(), Some(name));
        }
        assert_eq!(source_type_parameter_name(b"_").as_deref(), Some("_"));
        assert_eq!(source_identifier(b"_"), None);
        assert!(!is_java_identifier("_"));
        for raw in [
            JvmBytes(vec![0xed, 0xa0]),
            JvmBytes(vec![0xed, 0xa0, 0x80]),
            JvmBytes("𐐀T".as_bytes().to_vec()), // UTF-8 is not JVM MUTF-8.
            JvmBytes::from_unicode("bad-name"),
            JvmBytes::from_unicode("class"),
            JvmBytes::from_unicode("a\u{200b}b"),
        ] {
            assert_eq!(source_identifier(&raw.0), None, "{:?}", raw.0);
            assert_eq!(source_type_parameter_name(&raw.0), None, "{:?}", raw.0);
        }
        assert_eq!(source_type_parameter_name(&[0xc1, 0x9f]), None);

        let family_name = crate::source_proof::member_family_root_source_name;
        let child = JvmBytes::from_unicode("p/Outer$Inner");
        for name in ["p/Outer", "汉/𐐀Root", "Root$Carrier"] {
            assert_eq!(
                family_name(&JvmBytes::from_unicode(name).0, &child),
                Ok(name.replace('/', "."))
            );
        }
        let invalid = JvmBytes(vec![0xed, 0xa0]);
        assert_eq!(
            family_name(&invalid.0, &invalid),
            Err("root binary name cannot be used for a Java source path")
        );
        assert_eq!(
            family_name(b"p/_", &invalid),
            Err("member binary name cannot be used for a Java source path")
        );
        for name in ["p/_", "_/Root", "p/class", "p/a\u{200b}b", "p//Root"] {
            assert_eq!(
                family_name(&JvmBytes::from_unicode(name).0, &child),
                Err("root binary name has no proved Java source spelling")
            );
        }
        assert_eq!(
            family_name(b"p/Outer", &JvmBytes::from_unicode("p/_")),
            Ok("p.Outer".to_owned())
        );

        let static_name = crate::source_proof::static_member_root_source_name;
        for name in ["p/Outer", "汉/𐐀Root", "Root$Carrier"] {
            assert_eq!(
                static_name(&JvmBytes::from_unicode(name).0, &child.0),
                Some(name.replace('/', "."))
            );
        }
        for (root, member) in [
            (invalid.0.as_slice(), child.0.as_slice()),
            (b"p/Outer".as_slice(), invalid.0.as_slice()),
            (b"p/_".as_slice(), child.0.as_slice()),
            (b"p//Outer".as_slice(), child.0.as_slice()),
        ] {
            assert_eq!(static_name(root, member), None);
        }
        let decoded_child = JvmBytes::from_unicode("p/bad-name");
        assert_eq!(
            static_name(b"p/Outer", &decoded_child.0),
            Some("p.Outer".to_owned())
        );
        assert_eq!(
            family_name(b"p/Outer", &decoded_child),
            Err("member binary name cannot be used for a Java source path")
        );
    }

    #[test]
    fn is_java_keyword_matches_java_keywords_table_exactly() {
        assert_eq!(JAVA_KEYWORDS.len(), 54);
        for &kw in JAVA_KEYWORDS {
            assert!(is_java_keyword(kw), "missing keyword {kw}");
            assert!(!is_java_identifier(kw), "keyword must not be ident: {kw}");
        }
        // Contextual keywords and near-misses remain legal Java 8 identifiers.
        for non_kw in [
            "var",
            "yield",
            "record",
            "sealed",
            "permits",
            "when",
            "module",
            "open",
            "requires",
            "exports",
            "opens",
            "to",
            "uses",
            "provides",
            "with",
            "transitive",
            "__",
            "Class",
            "True",
            "False",
            "Null",
            "",
        ] {
            assert!(!is_java_keyword(non_kw), "unexpected keyword {non_kw}");
            assert_eq!(
                JAVA_KEYWORDS.contains(&non_kw),
                is_java_keyword(non_kw),
                "mismatch for {non_kw}"
            );
        }
    }

    #[test]
    fn is_java_identifier_matches_reference_across_all_ascii_1_and_2_char_and_unicode_hybrids() {
        let reference = |text: &str| -> bool {
            if text.is_empty() || JAVA_KEYWORDS.contains(&text) {
                return false;
            }
            let mut chars = text.chars();
            let first = chars.next().unwrap();
            identifier_ranges::contains(identifier_ranges::START, first)
                && chars.all(|c| identifier_ranges::contains(identifier_ranges::PART, c))
        };

        assert!(!is_java_identifier(""));
        assert_eq!(is_java_identifier(""), reference(""));

        // Exhaustive 128 ASCII 1-char strings.
        let mut buf = [0u8; 2];
        for b0 in 0u8..=0x7f {
            buf[0] = b0;
            let s = std::str::from_utf8(&buf[..1]).unwrap();
            assert_eq!(
                is_java_identifier(s),
                reference(s),
                "1-char ASCII 0x{b0:02x}"
            );
        }

        // Exhaustive 128 x 128 ASCII 2-char strings.
        for b0 in 0u8..=0x7f {
            buf[0] = b0;
            for b1 in 0u8..=0x7f {
                buf[1] = b1;
                let s = std::str::from_utf8(&buf[..2]).unwrap();
                assert_eq!(
                    is_java_identifier(s),
                    reference(s),
                    "2-char ASCII 0x{b0:02x} 0x{b1:02x}"
                );
            }
        }

        // All ASCII IdentifierIgnorable controls (0x00..=0x08, 0x0E..=0x1B, 0x7F) must be rejected.
        for ctrl in (0x00u8..=0x08)
            .chain(0x0eu8..=0x1b)
            .chain(std::iter::once(0x7fu8))
        {
            let c = ctrl as char;
            for candidate in [
                format!("{c}"),
                format!("a{c}"),
                format!("a{c}b"),
                format!("a{c}变量"),
                format!("变量{c}"),
            ] {
                assert!(
                    !is_java_identifier(&candidate),
                    "ASCII control 0x{ctrl:02x} must be rejected in {candidate:?}"
                );
                assert_eq!(is_java_identifier(&candidate), reference(&candidate));
            }
        }

        // Hybrid ASCII + Unicode, contextual keywords, supplementary chars, and ignorable Unicode.
        for sample in [
            "var",
            "yield",
            "record",
            "sealed",
            "permits",
            "when",
            "a\u{0301}",
            "\u{0301}a",
            "9变量",
            "a-变量",
            "while\u{0301}",
            "class\u{0301}",
            "_\u{0301}",
            "变量a",
            "变量0",
            "变量-a",
            "𐐀",
            "a𐐀",
            "_𐐀",
            "9𐐀",
            "a\u{200b}b",
            "\u{feff}a",
            "a\u{00ad}b",
            "$",
            "$_0",
            "_",
            "__",
        ] {
            assert_eq!(
                is_java_identifier(sample),
                reference(sample),
                "sample={sample:?}"
            );
        }
    }

    #[test]
    fn peel_array_brackets_handles_suffix_edge_cases() {
        for (input, expected_base, expected_count) in [
            ("", "", 0),
            ("int", "int", 0),
            ("[]", "", 1),
            ("[][]", "", 2),
            ("int[]", "int", 1),
            ("java.lang.String[][][]", "java.lang.String", 3),
            ("[", "[", 0),
            ("]", "]", 0),
            ("][", "][", 0),
            ("a[", "a[", 0),
            ("a]", "a]", 0),
            ("a[[]", "a[", 1),
            ("a[]]", "a[]]", 0),
            ("a[]b[]", "a[]b", 1),
            ("变量[][]", "变量", 2),
            ("𐐀[]", "𐐀", 1),
        ] {
            assert_eq!(
                peel_array_brackets(input),
                (expected_base, expected_count),
                "input={input:?}"
            );
            assert_eq!(
                peel_array_brackets(input).0,
                input.trim_end_matches("[]"),
                "trim_end_matches parity for {input:?}"
            );
        }
    }
}

/// The simple name one internal name states: everything after its last `/`, with `$` kept.
///
/// This is the name a class's **own** declaration and its constructors are spelled with. The package
/// the name states before that `/` is not dropped: it is written as the text's `package` statement
/// ([`class_package_name`]), which is the one place Java source states it. Only the last `/` is a package
/// boundary — `$` is a legal Java identifier character, so `p/More17$1` states the simple name
/// `More17$1`, exactly as `p/Outer$Inner` states `Outer$Inner`.
pub fn class_simple_name(raw: &[u8]) -> Option<String> {
    let simple = match raw.iter().rposition(|byte| *byte == b'/') {
        Some(position) => &raw[position + 1..],
        None => raw,
    };
    source_class_name_bytes(simple)
}

/// The package one internal name states, as a `package` statement spells it, or `None` for a name
/// that states none (the default package).
///
/// The package is the internal name in front of its last `/`, with every remaining `/` written as
/// `.` — the same rule [`source_class_name`] applies to the whole name. `None` means the text writes no
/// `package` line at all: a name with no `/` is in the unnamed package, which source spells with no
/// statement rather than with an empty one.
pub fn class_package_name(raw: &[u8]) -> Option<String> {
    let position = raw.iter().rposition(|byte| *byte == b'/')?;
    source_class_name_bytes(&raw[..position])
}
