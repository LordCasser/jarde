//! One class file presented as Java source: its declaration, its fields and its member bodies.
//!
//! # What this module owns, and what it does not
//!
//! The reads belong to the layers below, and this module performs none of them itself: the class's
//! declaration, its fields and its method records are the class read [`crate::Engine::class_source`]
//! binds and walks, and every member body is one analysis run with the presentation of that same
//! run's payload — the run [`crate::Engine::recover_method`] performs, on the class that entry
//! prepares once for the whole presentation. What lives here is the root-crate request type
//! ([`ClassSourceRequest`]) beside verbatim re-exports of the class-source model and assembly
//! vocabulary owned by `jarde-java`.
//!
//! # Every member says what it is
//!
//! A class file is not source and this text does not claim to be one; what it must never do is let
//! a member look like something it is not:
//!
//! * a member whose declaration carries no `Code` attribute — an `abstract` or `native` member — is
//!   written as the declaration it is (`public abstract void run();`) with a `// jarde:` marker
//!   above it, and no run is performed for it (there is no body to run on);
//! * a member whose recovery run stopped, produced an artifact holding no statement, or was refused
//!   keeps its declaration and a block whose whole content is the marker that says so: an empty
//!   body is never written for a body that was not recovered;
//! * a member whose raw descriptor is not one this presentation can read as a Java type gets a
//!   marker and no declaration at all, and no run is performed for it either.
//!
//! `// jarde:` is the one marker prefix, so a reader — or a `grep` — finds every place where the
//! text is not a full recovery, and the same lines are published per member in the report
//! ([`ClassSourceField::markers`], [`ClassSourceMethod::markers`]).
//!
//! # What the text is not
//!
//! It is not a compilable project, and it does not claim to be one. The one `package` statement it
//! writes is the package the class's **own** internal name states — `a/b/C` declares `a.b`, and a
//! name with no `/` is the default package and declares none — which is a statement about that name
//! and not about the directory the class was found in. No `import` is resolved or elided, no
//! resource is parsed and no annotation type is resolved outside this class file. An isolated
//! physical member remains named `p.Outer$Inner`; only a separately proved root/child relation,
//! capture, call census and complete bodies can publish a nested root source unit.
//!
//! What the text writes about a declaration is what the class file's own attributes say about it,
//! and never an inference from anything else:
//!
//! * a field's `ConstantValue` (JVMS 4.7.2) is its own initializer; an ordinary interface's
//!   `<clinit>` value reaches a declaration only after the complete field group, evaluation order
//!   and runtime initialization phase have been proved. The original field and method reports stay
//!   available beside that source projection;
//! * a member's `Exceptions` (JVMS 4.7.4) is its `throws` clause, in the attribute's own order, and
//!   no exception is ever inferred from an `athrow`;
//! * a member's `AnnotationDefault` (JVMS 4.7.22) is its `default <literal>`.
//!
//! A value this presentation has no literal for — an unsupported NaN bit pattern, a nested
//! annotation with an invalid source name, or a floating-point field initializer — is written as
//! no initializer and no default rather than guessed. Names are spelled
//! the one way source spells them (`/` becomes `.`, and nothing else), and the raw bytes of every
//! name and descriptor stay published in the report.
//!
//! # Determinism
//!
//! The text is a pure function of the class bytes, the request and the budget's *limits*: no
//! ordering comes from a map, no name is invented twice, no timestamp and no count from a previous
//! run is written. The one field two runs of the same request may differ in is the elapsed clock in
//! `usage`, which is not part of the text.

use crate::facade::{ClassRef, EnvironmentRequest};
use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------------------------
// The request
// ---------------------------------------------------------------------------------------------

/// One class-source request: the class to present, and the environment it is read in.
///
/// The two fields are the method operations' own shape ([`crate::MethodOperationRequest`]) for the
/// class-level target, so a caller that can name a class for [`crate::Engine::class_view`] can name
/// one here with the same [`ClassRef`] and the same [`EnvironmentRequest`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClassSourceRequest {
    /// Requested output syntax; independent of the runtime environment.
    pub source_target: crate::SourceTarget,
    /// The class to present: a friendly name searched with the navigation rules over the
    /// environment's scope, or the physical definition a listing handed back. Several definitions
    /// of one name are all returned as candidates and nothing is presented (see
    /// [`crate::OperationOutcome`]).
    pub class: ClassRef,
    /// The environment this request runs in: the physical view its scope is read under, the policy
    /// that states its roots, and the runtime profile every member's recovery is presented under.
    pub environment: EnvironmentRequest,
}

// ---------------------------------------------------------------------------------------------
// Public report and projection vocabulary (owned by `jarde-java::class_unit::source_model`)
// ---------------------------------------------------------------------------------------------

pub use jarde_java::class_unit::source_model::{
    ClassAnnotationAttribute, ClassSourceAnonymousInterfaceProjection, ClassSourceBodySegment,
    ClassSourceBridgeProof, ClassSourceDeclaration, ClassSourceDirectOverrideProof,
    ClassSourceEnumConstructorText, ClassSourceEnumProjectionTexts, ClassSourceEnumSwitchEntry,
    ClassSourceEnumSwitchProof, ClassSourceField, ClassSourceInitializerField,
    ClassSourceInitializerProof, ClassSourceMemberCalls, ClassSourceMemberCapture,
    ClassSourceMemberChild, ClassSourceMemberFamily, ClassSourceMemberProjection,
    ClassSourceMemberRelation, ClassSourceMethod, ClassSourceNestedAnnotationFamily,
    ClassSourceNestedAnnotationProjection, ClassSourceNestedEnumFamily,
    ClassSourceNestedEnumProjection, ClassSourceOutcome, ClassSourceProjectedMemberEmission,
    ClassSourceProjectedMemberText, ClassSourceProjectionInputs, ClassSourceReport,
    ClassSourceRunFacts, MemberAnnotationAttribute, MemberAnnotationUses, MemberCallProof,
    MemberCallRefusal, MemberCaptureProof, MemberCaptureRead, MemberFamilyDerivedKind,
    MemberFamilyDerivedProjection, MemberFamilyPhysicalAnchor, OuterSuperBridgeClosureProof,
    OuterSuperBridgeProof, OuterSuperCallProof, ParameterAnnotationAttribute,
    ParameterAnnotationUses, StaticMemberCallProof, TypeAnnotationAttribute, TypeAnnotationUse,
    TypeAnnotationUses,
};

// ---------------------------------------------------------------------------------------------
// Crate-internal assembly types shared with `src/facade.rs` host adapters and unit tests
// ---------------------------------------------------------------------------------------------

pub(crate) use jarde_java::class_unit::source_model::{
    ClassSourceAssemblyContext, ClassSourceEnumConstantProof,
};
#[cfg(test)]
pub(crate) use jarde_java::class_unit::source_model::{
    ClassSourceTextContext, EnumConstructorSourceTail, ProvedEnumBodyConstant,
    ProvedEnumConstantGroup, ResolvedInnerClass, prepare_enum_constant_body_source_projection,
    proved_package_info_source, read_class_source_assembly_context, source_text,
};

#[cfg(test)]
mod tests;
