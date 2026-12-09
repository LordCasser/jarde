//! The task-oriented commands: friendly parameters over the library's own entries.
//!
//! Six *report* commands, each a parameter layer over the library entry that owns the work — the two
//! evidence levels of the class listing, the member listing, the reference scan and its grouping,
//! the class view, the task-oriented recovery, and the class-source presentation that assembles one
//! class as Java text. What this module owns for them is exactly three things: the mapping from a
//! friendly parameter to a library request, the two renderings of the one report that came back, and
//! the exit status that report's own planes state. The seventh command,
//! `export`, is a *stream*: its records leave as the library produces them instead of becoming one
//! document, so it lives in [`crate::export`] and shares the plumbing — the parameters, the opened
//! request and the classification of a failure — that is stated here.
//!
//! The three are deliberately narrow:
//!
//! * **the library's document is the JSON document.** A command writes the report's own
//!   serialization — the bytes `serde_json` produces for the library value, envelope-free, with no
//!   renamed field and no plane of its own — so a caller can compare it field by field with what
//!   the library answers for the same request. The adapter adds nothing to a report, which is also
//!   why it reads nothing for one: every identity, count and diagnostic in the document is the
//!   library's.
//! * **the text rendering is a projection of that document.** Every line names the JSON field path
//!   it renders (`items.3.identity = {...}`), so "the text says what the JSON says" is a property
//!   of how it is written rather than a claim to be trusted. The one body a report carries — the
//!   recovered Java text — is written verbatim, because the field it comes from *is* the text.
//! * **diagnostics never travel with the body.** In text mode the report's content goes to standard
//!   output (or to `--output`) and its bookkeeping planes — `limits`, `usage`, `coverage`,
//!   `execution`, `diagnostics` — go to standard error; in JSON mode they are all fields of the one
//!   document. A code body is therefore never a place a diagnostic can end up in.
//!
//! The exit status is the report's own classification rather than a re-derivation of it: a report
//! whose execution planes are all `Complete` exits 0, an `Ambiguous` outcome (the library bound
//! several identities and ran nothing) exits 3, an `Incomplete` outcome (the name search did not
//! finish, so nothing was bound and nothing ran) exits 4 like any other stopped report, and a
//! `Performed` report that stopped — reliable prefix and all — exits 4 instead of pretending to be
//! a success. A parameter or request-level refusal exits 2, and a document that could not be
//! delivered exits 1.
//!
//! Where the chain hands an identity on, the option takes the *inner* identity type the library
//! publishes (`PhysicalDefinitionId`, `PhysicalMethodId`), so the value a listing printed is
//! consumed verbatim rather than reassembled from a name, an ordinal and a digest.

use crate::ErrorResponse;
use clap::{ArgAction, Args, Subcommand, ValueEnum};
use jarde::{
    ArtifactInput, ArtifactKind, ArtifactSnapshot, BOOT_LOADER_ID, BodyRef, Budget, BudgetOverride,
    BytecodeRange, ClassFilterBasis, ClassListingFilter, ClassListingPage, ClassNameQuery,
    ClassRef, ClassSourceReport, ClassSourceRequest, ClassViewReport, ClassViewRequest,
    CompositeProjectionPolicy, CompositeQueryCursor, CompositeQueryRequest, CompositeRecoveryStage,
    CompositeRecoveryTarget, CompositeResolutionStage, CompositeSourceMode, ConsumerKind,
    ConsumerSchema, CountedBudgetDimension, EmissionStyle, Engine, EnvironmentPolicy,
    EnvironmentRequest, Error, ExecutionReport, FocusRecoveryMode, FocusSeed, FocusSession,
    FocusSessionConfig, FocusStrategy, FocusWindow, FocusWindowBudget, JvmBytes, LayoutMode,
    LoadRoot, LoaderId, MethodDisassemblyReport, MethodOperationRequest, MethodRecoveryReport,
    MethodRef, MultiReleasePolicy, OperationOutcome, PhysicalDefinitionId, PhysicalScope,
    PhysicalView, QueryRelation, QueryRequest, QueryTarget, RecoveryEvidenceKind,
    RecoveryEvidenceRequest, ReferenceGrouping, ReferenceSource, RuntimeProfile, SourceTarget,
    SourceTreePathPolicy, SourceTreeRequest, SymbolRef, TerminationReason, UsageSnapshot,
    resolver::DispatchScope, task_budget, task_limits,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// The exit status of a command whose report executed completely.
pub const EXIT_COMPLETE: u8 = 0;
/// The exit status of a command whose document could not be delivered.
pub const EXIT_DELIVERY: u8 = 1;
/// The exit status of a usage or request-level input error.
pub const EXIT_USAGE: u8 = 2;
/// The exit status of a friendly name that bound several physical identities.
pub const EXIT_AMBIGUOUS: u8 = 3;
/// The exit status of a report whose execution stopped before its scope did — a performed report
/// that stopped, or a name selection the search could not finish.
pub const EXIT_INCOMPLETE: u8 = 4;

/// The JSON path of the one text body a task report carries: the recovery's own Java text.
///
/// It is a *field path*, not a second rendering: the text mode writes the value this path holds,
/// byte for byte, so `--format text --output A.java` writes exactly what the JSON document holds
/// under `recovered.recovery.text` — no header, no diagnostic and no added newline.
const RECOVERED_BODY: &[&str] = &["recovered", "recovery", "text"];

/// The consumer schema version a reference scan declares.
///
/// It is the version this engine serves: `jarde-query` keeps the served version to itself and
/// answers a request that names another with its own `query_consumer_schema_version` error, so a
/// build serving a different version refuses the request explicitly instead of scanning under a
/// schema the caller never named. The report echoes the schema it ran under either way.
const CONSUMER_SCHEMA_VERSION: u16 = 1;

#[derive(Debug, Subcommand)]
/// One task command.
///
/// The variants are the whole surface: `main` hands one of them to [`run`], and nothing else in
/// this crate reaches the library's task entries.
pub(crate) enum Command {
    /// List the classes a physical scope holds.
    ///
    /// Library entry: `Engine::list_class_declarations` — every candidate's own header really read,
    /// each item carrying the physical definition identity a later command consumes — or
    /// `Engine::list_class_candidates` for the same partition read from entry names alone.
    ListClasses(ListClasses),
    /// List one class definition's own members.
    ///
    /// Library entry: `Engine::list_members`, addressed by the definition identity a listing
    /// printed. No body is read and no analysis runs; a member that declares a `Code` attribute
    /// states exactly that, at its position.
    ListMembers(ListMembers),
    /// Look at the references to one named symbol over a physical scope.
    ///
    /// Library entries: `Engine::query` for the scan and `ReferenceGrouping::from_query` for the
    /// grouping the scan's own planes are moved into. The adapter picks no relation of its own, no
    /// consumer category and no page size: those are the request's statement.
    References(References),
    /// Open one class's code: its declaration, its members, and the method bodies asked for.
    ///
    /// Library entry: `Engine::class_view`. A body is decoded out of the same one class read the
    /// members came from, one `method_bodies` attempt each, and a body nobody asked for is not read
    /// at all.
    ClassView(ClassView),
    /// Symbolically disassemble one method's bytecode with resolved symbols and jump targets.
    ///
    /// Library entry: `Engine::disassemble_method` — binds the class once, resolves the method
    /// without invoking IR or Java decompilation, and prints the rendered disassembly text in
    /// `--format text` (or the structured report in `--format json`).
    Disassemble(Disassemble),
    /// Recover one method's Java presentation.
    ///
    /// Library entry: `Engine::recover_target` — one analysis run under the operation's own stage
    /// table and the presentation of that very run's payload, beside the environment the caller
    /// declared and the identities the library bound.
    Recover(Recover),
    /// Present one whole class as Java source: its declaration, its fields and every member's body.
    ///
    /// Library entry: `Engine::class_source` — the class view's own read for the declaration and the
    /// member tables, and one single-method recovery per member that declares a body, assembled into
    /// one text. The text is the command's content in `--format text` (the shortcut's main path) and
    /// the library's own report is the document in `--format json`, as for every other command here.
    ClassSource(ClassSource),
    /// Export every method declaration of a physical scope as one JSONL stream.
    ///
    /// Library entry: `Engine::recover_all` — one bulk operation over the scope, one record per class
    /// prepared, method result and class end — written to `--output` as the library produces it. This
    /// is the one command whose delivery is a stream rather than a rendered document: its parameters,
    /// its records and its exit statuses live in [`crate::export`], and what it shares with the
    /// commands above is the plumbing this module owns.
    Export(crate::export::Export),
    /// Run an explicit three-stage composite query (structural filter, optional declaration/dispatch
    /// resolution, and optional on-demand Java source delivery).
    ///
    /// Library entry: `Engine::composite_query` — zero separate semantic logic in the CLI adapter;
    /// per-stage coverage, top-level execution, skipped items, and continuation cursor come directly
    /// from the library report.
    Composite(Composite),
    /// Export an artifact-level `.java` source tree and machine-readable manifest (JV-B).
    ///
    /// Library entry: `Engine::export_source_tree` — zero separate scheduler or recoverer in the
    /// CLI adapter.
    SourceTree(SourceTree),
    /// Focus on one class or method hot region: bounded neighborhood closure, header-only boundary
    /// frontier, method-windowed lazy recovery, and optional hot-region `.java` export.
    ///
    /// Library entry: `FocusSession::focus` / `FocusSession::export_hot_region`.
    Focus(Focus),
}

/// The parameters every task command carries.
///
/// The five are the request's own statements, not the adapter's: which artifact to open, which
/// physical scope to scan, which dimensions of the bounded default budget to replace, which
/// rendering to write, and where it goes. Nothing here selects a target or reads a byte.
#[derive(Debug, Args)]
struct Common {
    /// The artifact to open: an archive or a standalone class file.
    #[arg(long, value_name = "PATH")]
    input: PathBuf,
    /// The physical scope to scan, as a `PhysicalScope` document (or `@FILE`); defaults to
    /// `{"kind":"snapshot_all"}`, the whole opened snapshot.
    ///
    /// `{"kind":"artifact_tree","root_container":…}` scans one container the caller names — the
    /// identity an `enumerate_artifact_tree` request printed. No root is inferred from a path here.
    #[arg(long, value_name = "JSON")]
    scope: Option<String>,
    /// One budget override, `dimension=limit`, repeatable.
    ///
    /// Any of the 16 overridable dimensions (the 15 counted dimensions and `elapsed_millis`) may be
    /// replaced; every other dimension keeps its command's bounded default. An unknown dimension or
    /// a zero limit is a usage error, never a silent default.
    #[arg(long = "budget", value_name = "DIMENSION=LIMIT", action = ArgAction::Append)]
    budget: Vec<String>,
    /// The output format: `text` renders the report's content to standard output and its
    /// bookkeeping planes to standard error, `json` writes the library's own document.
    #[arg(long, value_enum, default_value = "text")]
    format: Format,
    /// Write the document to FILE instead of standard output.
    ///
    /// The document is serialized and checked against `output_bytes` before the file is touched, so
    /// a refused charge leaves no file behind — and it is the same serialization, the same check and
    /// the same bytes standard output would have received.
    #[arg(long, value_name = "FILE")]
    output: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
enum Format {
    Text,
    Json,
}

/// Which evidence level of the class listing the command asks for.
#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
enum Evidence {
    /// Every candidate's own header is read: one `class_headers` attempt each, the declaration it
    /// states, and the physical definition identity a later command is addressed by.
    Declarations,
    /// The partition of the scope read from entry names alone: no header, no class byte, and no
    /// claim that an entry holds a class.
    Candidates,
}

/// Which name source class listing filters match against.
#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
enum MatchBasisArg {
    /// Match against each candidate's logical internal name derived from its archive path
    /// (default; skips reading headers for filtered-out and out-of-page candidates).
    Path,
    /// Match against each class's declared `this_class` internal name read from its header.
    Declared,
}

impl MatchBasisArg {
    fn into_library(self) -> ClassFilterBasis {
        match self {
            Self::Path => ClassFilterBasis::CandidatePath,
            Self::Declared => ClassFilterBasis::DeclaredName,
        }
    }
}

#[derive(Debug, Args)]
pub(crate) struct ListClasses {
    #[command(flatten)]
    common: Common,
    /// The evidence level this listing reads at.
    #[arg(long, value_enum, default_value = "declarations")]
    evidence: Evidence,
    /// Filter classes whose internal name starts with PREFIX (`.` normalized to `/`).
    #[arg(long, value_name = "PREFIX")]
    prefix: Option<String>,
    /// Filter classes directly in PACKAGE (`.` normalized to `/`; empty string matches the default
    /// package).
    #[arg(long, value_name = "PACKAGE")]
    package: Option<String>,
    /// Filter classes whose internal name contains SUBSTR (case-sensitive).
    #[arg(long, value_name = "SUBSTR")]
    contains: Option<String>,
    /// Name source to match filters against (`path` or `declared`).
    #[arg(long, value_enum, default_value = "path")]
    match_basis: MatchBasisArg,
    /// Number of matching classes to skip before collecting this page.
    #[arg(long, value_name = "COUNT", default_value_t = 0)]
    offset: usize,
    /// Maximum number of matching classes to return in this page (must be >= 1).
    #[arg(long, value_name = "COUNT")]
    limit: Option<usize>,
}

#[derive(Debug, Args)]
pub(crate) struct ListMembers {
    #[command(flatten)]
    common: Common,
    /// The class's physical definition identity, exactly as a listing printed it (JSON, or
    /// `@FILE`).
    ///
    /// The value is the library's own `PhysicalDefinitionId` document, consumed verbatim: its
    /// location, class-bytes digest and variant are verified against the snapshot this command
    /// opened, and a definition of another snapshot is an input error rather than a same-named
    /// substitute.
    #[arg(long, value_name = "JSON")]
    definition: String,
}

#[derive(Debug, Args)]
pub(crate) struct References {
    #[command(flatten)]
    common: Common,
    /// The class the referenced symbol's owner is named by: `a/b/C` (a class file's internal name)
    /// or `a.b.C` (source-style dotted).
    #[arg(long, value_name = "NAME")]
    class_name: String,
    /// What kind of symbol is referenced.
    #[arg(long, value_enum, default_value = "class")]
    member: MemberKind,
    /// The member's raw name, as the listing printed it.
    #[arg(long, value_name = "NAME")]
    member_name: Option<String>,
    /// The member's raw descriptor, byte for byte.
    #[arg(long, value_name = "DESCRIPTOR")]
    descriptor: Option<String>,
    /// The relation to scan for.
    ///
    /// The `literal_value` relation is not offered here: its target is a literal, and this command
    /// names symbols. The legacy `query` operation carries that one, and a cursor with it.
    #[arg(long, value_enum, default_value = "mentions-symbol")]
    relation: Relation,
    /// One consumer category the scan declares, by the library's own snake_case name (for example
    /// `invocation`, `field`, `type`); repeatable.
    ///
    /// At least one is required: the engine serves no implicit category set, and a scan that named
    /// none would be answered with a coverage claim nobody asked for.
    #[arg(long = "consumer", value_name = "KIND", action = ArgAction::Append)]
    consumers: Vec<String>,
    /// The page item limit; `0` means "no page limit".
    ///
    /// A task request carries no cursor: continuing a paged answer stays the legacy `query`
    /// operation's, where the cursor identity is replayed verbatim.
    #[arg(long = "max-items", default_value_t = 0)]
    max_items: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
enum RecoverModeArg {
    Method,
    ClassSource,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
enum RecoverTargetArg {
    Enclosing,
    ResolvedTarget,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
enum ProjectionPolicyArg {
    Standard,
    PreserveExplicitCasts,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
enum SourceTreePathPolicyArg {
    DisambiguatePhysical,
    RefuseCollision,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
enum EmissionStyleArg {
    Ergonomic,
    Canonical,
}

impl EmissionStyleArg {
    fn into_library(self) -> EmissionStyle {
        match self {
            Self::Ergonomic => EmissionStyle::Ergonomic,
            Self::Canonical => EmissionStyle::Canonical,
        }
    }
}

#[derive(Debug, Args)]
pub(crate) struct SourceTree {
    #[command(flatten)]
    common: Common,
    #[command(flatten)]
    source: SourceArgs,
    #[command(flatten)]
    environment: EnvironmentArgs,
    /// Target directory where `.java` units (and optional resources) are written.
    #[arg(long, value_name = "DIR")]
    output_dir: PathBuf,
    /// Explicitly opt in to copying non-class resource entries into `resources/` under
    /// `--output-dir` (budget-charged; off by default).
    #[arg(long)]
    copy_resources: bool,
    /// Collision handling policy for multiple physical entries mapping to the same relative path.
    #[arg(long, value_enum, default_value = "disambiguate-physical")]
    path_policy: SourceTreePathPolicyArg,
    /// Optional path to write the JSON manifest file using `create_new` (in addition to normal
    /// command output).
    #[arg(long, value_name = "FILE")]
    manifest: Option<PathBuf>,
    /// How many class tasks run concurrently within each nesting wave: `auto` or a positive count.
    #[arg(long, value_name = "auto|N", default_value = "auto")]
    jobs: String,
    /// Java source presentation style: `ergonomic` (imports + bit-exact decimal floats) or
    /// `canonical` (exact proof-anchored FQCNs, hex floats, and provenance banners).
    #[arg(long, value_enum, default_value = "ergonomic")]
    style: EmissionStyleArg,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
enum FocusDirectionArg {
    /// Foreground-fast closure: hierarchy + outgoing calls (zero full-JAR scan).
    Foreground,
    /// Inheritance / enclosing / nest / permitted-subclass neighborhood only.
    Hierarchy,
    /// Outgoing constant-pool or method-windowed callee neighborhood only.
    Outgoing,
    /// Incoming reverse references accelerated by 256-byte `CpBloom`.
    Incoming,
    /// Full neighborhood: hierarchy + outgoing + incoming reverse references.
    Both,
    /// Hierarchy + same-package sibling classes.
    Package,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
enum FocusRecoveryArg {
    None,
    Methods,
    Classes,
}

#[derive(Debug, Args)]
pub(crate) struct Focus {
    #[command(flatten)]
    common: Common,
    #[command(flatten)]
    source: SourceArgs,
    #[command(flatten)]
    environment: EnvironmentArgs,
    /// Seed class name (`a/b/C` or `a.b.C`).
    #[arg(long, value_name = "NAME")]
    class_name: String,
    /// Optional seed method name (activates method-windowed outgoing scan & lazy method recovery).
    #[arg(long, value_name = "NAME")]
    method: Option<String>,
    /// Optional exact JVM method descriptor (requires `--method`).
    #[arg(long, value_name = "DESCRIPTOR")]
    descriptor: Option<String>,
    /// Expansion direction preset.
    #[arg(long, value_enum, default_value = "foreground")]
    direction: FocusDirectionArg,
    /// Opt in to same-class self-referencing method call and field reference edges.
    #[arg(long)]
    include_same_class: bool,
    /// Opt in to deterministic external (out-of-snapshot) class/member symbol summaries.
    #[arg(long)]
    include_external: bool,
    /// Expansion hop depth for neighborhood closure.
    #[arg(long, default_value_t = 1)]
    depth: u32,
    /// Maximum core classes included in the hot region.
    #[arg(long, default_value_t = 16)]
    max_classes: usize,
    /// Maximum header-only boundary classes attached to the hot region.
    #[arg(long, default_value_t = 64)]
    max_boundary: usize,
    /// Lazy recovery depth inside the hot region (`none`, `methods`, `classes`).
    #[arg(long, value_enum, default_value = "none")]
    recover: FocusRecoveryArg,
    /// Java source presentation style when recovering whole classes (`ergonomic` or `canonical`).
    #[arg(long, value_enum, default_value = "ergonomic")]
    style: EmissionStyleArg,
    /// Optional output directory to export ONLY this hot region's recovered `.java` files.
    #[arg(long, value_name = "DIR")]
    output_dir: Option<PathBuf>,
    /// Optional path to write the JSON manifest file using `create_new`.
    #[arg(long, value_name = "FILE")]
    manifest: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub(crate) struct Composite {
    #[command(flatten)]
    common: Common,
    /// The class the referenced symbol's owner is named by (`a/b/C` or `a.b.C`).
    #[arg(long, value_name = "NAME")]
    class_name: String,
    /// What kind of symbol is referenced.
    #[arg(long, value_enum, default_value = "class")]
    member: MemberKind,
    /// The member's raw name.
    #[arg(long, value_name = "NAME")]
    member_name: Option<String>,
    /// The member's raw descriptor.
    #[arg(long, value_name = "DESCRIPTOR")]
    descriptor: Option<String>,
    /// Stage 1 structural relation.
    #[arg(long, value_enum, default_value = "mentions-symbol")]
    relation: Relation,
    /// Stage 1 structural consumer categories (repeatable; at least one required).
    #[arg(long = "consumer", value_name = "KIND", action = ArgAction::Append)]
    consumers: Vec<String>,
    /// Stage 1 page item limit (`0` = no page limit).
    #[arg(long = "max-items", default_value_t = 0)]
    max_items: u64,
    /// Enable Stage 2 declaration resolution under the declared environment.
    #[arg(long)]
    resolve: bool,
    /// Enable Stage 2 bounded known-candidate dispatch over the declared physical scope.
    #[arg(long)]
    dispatch: bool,
    /// Enable Stage 3 on-demand Java source delivery (`method` or `class-source`).
    #[arg(long, value_enum)]
    recover_mode: Option<RecoverModeArg>,
    /// Which physical unit Stage 3 recovers (`enclosing` or `resolved-target`).
    #[arg(long, value_enum, default_value = "enclosing")]
    recover_target: RecoverTargetArg,
    /// Java source syntax target for Stage 3 (7 or 8); rejected when Stage 3 is not requested.
    #[arg(long, value_name = "RELEASE")]
    source_target: Option<u16>,
    /// Stage 3 projection policy bound into the cursor.
    #[arg(long, value_enum, default_value = "standard")]
    projection_policy: ProjectionPolicyArg,
    /// Continuation cursor from a previous page (JSON or `@FILE`).
    #[arg(long, value_name = "JSON")]
    cursor: Option<String>,
    #[command(flatten)]
    environment: EnvironmentArgs,
    #[command(flatten)]
    evidence: EvidenceArgs,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
enum MemberKind {
    Class,
    Method,
    Field,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
enum Relation {
    MentionsSymbol,
    ConstantPoolContains,
    ReferencesDefinition,
    MayDispatchTo,
}

impl Relation {
    /// The library relation this parameter names.
    ///
    /// The mapping is spelled out rather than derived through `Serialize`: a `ValueEnum` spelling
    /// and a wire spelling that happened to agree today are two facts, and a rename of one would
    /// otherwise silently change which relation the caller asked for.
    fn into_query(self) -> QueryRelation {
        match self {
            Self::MentionsSymbol => QueryRelation::MentionsSymbol,
            Self::ConstantPoolContains => QueryRelation::ConstantPoolContains,
            Self::ReferencesDefinition => QueryRelation::ReferencesDefinition,
            Self::MayDispatchTo => QueryRelation::MayDispatchTo,
        }
    }
}

#[derive(Debug, Args)]
pub(crate) struct ClassView {
    #[command(flatten)]
    common: Common,
    /// The class to view, by the name the caller spells: `a/b/C` or `a.b.C`.
    #[arg(long, value_name = "NAME")]
    class_name: Option<String>,
    /// The class to view, by the physical definition identity a listing printed (JSON, or `@FILE`).
    #[arg(long, value_name = "JSON")]
    definition: Option<String>,
    /// One method body to read, as `name` or `name(descriptor)`; repeatable.
    ///
    /// A name without a descriptor is the overload case: every declared descriptor is a candidate,
    /// and the library answers with them instead of reading a body it cannot tell apart.
    #[arg(long = "body", value_name = "NAME[(DESCRIPTOR)]", action = ArgAction::Append)]
    body: Vec<String>,
    /// One method body to read, by the physical method identity a member listing printed (JSON, or
    /// `@FILE`); repeatable.
    #[arg(long = "body-method", value_name = "JSON", action = ArgAction::Append)]
    body_method: Vec<String>,
}

#[derive(Debug, Args)]
pub(crate) struct Disassemble {
    #[command(flatten)]
    common: Common,
    /// The class to inspect: a name (`a/b/C`, a class file's internal name, or `a.b.C`,
    /// source-style dotted), or the physical definition identity a listing printed as a JSON
    /// document (or `@FILE`).
    ///
    /// The two are told apart by their first byte and nothing else: a value that starts with `{` or
    /// `@` is the identity document, and anything else is a name. A name matching several physical
    /// definitions is answered with every candidate and disassembles nothing (exit 3).
    #[arg(long, value_name = "NAME|JSON")]
    class: String,
    /// The method's raw name, as the listing printed it (for example `main`, `<init>`, `<clinit>`).
    #[arg(long, value_name = "NAME")]
    method: String,
    /// The method's raw JVM descriptor, byte for byte (for example `([Ljava/lang/String;)V`).
    ///
    /// Optional: a name declared with several descriptors is answered with those candidates instead
    /// of guessing an overload (exit 3).
    #[arg(long, value_name = "DESCRIPTOR")]
    descriptor: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct ClassSource {
    #[command(flatten)]
    source: SourceArgs,
    #[command(flatten)]
    common: Common,
    #[command(flatten)]
    evidence: EvidenceArgs,
    /// The class to present: a name (`a/b/C`, a class file's internal name, or `a.b.C`,
    /// source-style dotted), or the physical definition identity a listing printed as a JSON
    /// document (or `@FILE`).
    ///
    /// The two are told apart by their first byte and nothing else: a value that starts with `{` or
    /// `@` is the identity document, and anything else is a name. A name matching several physical
    /// definitions is answered with every candidate and presents nothing (exit 3).
    #[arg(long, value_name = "NAME|JSON")]
    class: String,
    /// Java source presentation style (`canonical` by default; `ergonomic` enables safe imports
    /// and readability simplifications without canonical source-map offsets).
    #[arg(long, value_enum, default_value = "canonical")]
    style: EmissionStyleArg,
    #[command(flatten)]
    environment: EnvironmentArgs,
}

#[derive(Debug, Args)]
pub(crate) struct Recover {
    #[command(flatten)]
    source: SourceArgs,
    #[command(flatten)]
    common: Common,
    #[command(flatten)]
    evidence: EvidenceArgs,
    /// The method to recover, by the physical method identity a member listing printed (JSON, or
    /// `@FILE`).
    #[arg(long, value_name = "JSON")]
    method: Option<String>,
    /// The method's declaring class, by the name the caller spells: `a/b/C` or `a.b.C`.
    #[arg(long, value_name = "NAME")]
    class_name: Option<String>,
    /// The method's raw name, as the listing printed it.
    #[arg(long, value_name = "NAME")]
    method_name: Option<String>,
    /// The method's raw descriptor, byte for byte.
    ///
    /// Optional: a name declared with several descriptors is answered with those candidates instead
    /// of an elected overload.
    #[arg(long, value_name = "DESCRIPTOR")]
    descriptor: Option<String>,
    /// Java source presentation style (`canonical` by default; `ergonomic` enables import-free
    /// method-local readability simplifications without canonical source-map offsets).
    #[arg(long, value_enum, default_value = "canonical")]
    style: EmissionStyleArg,
    #[command(flatten)]
    environment: EnvironmentArgs,
}

/// Output language options belong only to source-bearing commands.
#[derive(Debug, Args)]
pub(crate) struct SourceArgs {
    /// Java source syntax to emit (7, 8, 17, or 21); does not select runtime classes or APIs.
    #[arg(long, value_name = "RELEASE", default_value = "8")]
    source_target: u16,
}

impl SourceArgs {
    pub(crate) fn target(&self) -> Result<jarde::SourceTarget, Error> {
        jarde::SourceTarget::new(self.source_target)
    }
}

/// The optional evidence a recovery-bearing command materializes (change
/// `add-demand-driven-core-results`, D1).
///
/// The default is *nothing optional*: the ordinary recovery delivers the necessary results — the
/// artifact, its planes, its core gaps and its stops — and a caller that wants the detail records of
/// the audit asks for them by name. The two shorthands are `essential` (the default, stated) and
/// `all` (every category this entry materializes), and a spelling the library's own vocabulary does
/// not hold is a usage error rather than an ignored word.
#[derive(Debug, Args)]
pub(crate) struct EvidenceArgs {
    /// One category to materialize, by the library's own snake_case name: `source_map`,
    /// `region_details`, `rule_details`, `name_details`, `read_details`; or `all`/`essential`.
    /// Repeatable.
    #[arg(long = "evidence", value_name = "KIND", action = ArgAction::Append)]
    evidence: Vec<String>,
    /// The driver method's own bytecode range the selected evidence is restricted to, written
    /// `START..END` (the end exclusive), for example `--evidence-bci 0..12`.
    #[arg(long = "evidence-bci", value_name = "START..END")]
    evidence_bci: Option<String>,
}

impl EvidenceArgs {
    /// The selection these arguments state.
    ///
    /// The names are read through [`RecoveryEvidenceKind::parse`], so this adapter can neither spell
    /// a category the library does not know nor drop one it does; `read_details` parses and is then
    /// refused by the library itself, with the library's own code, because the category a request
    /// knows and an entry materializes are two different statements.
    pub(crate) fn selection(&self) -> Result<RecoveryEvidenceRequest, Error> {
        let mut kinds = Vec::new();
        for spelling in &self.evidence {
            match spelling.as_str() {
                "all" => {
                    if self.evidence.len() > 1 {
                        return Err(Error::invalid_input(
                            "cli_evidence_kind",
                            "`all` states every evidence category and cannot be combined with a named one",
                        ));
                    }
                    kinds = RecoveryEvidenceKind::SUPPORTED.to_vec();
                }
                "essential" => {
                    if self.evidence.len() > 1 {
                        return Err(Error::invalid_input(
                            "cli_evidence_kind",
                            "`essential` states that no optional evidence is wanted and cannot be combined with a named category",
                        ));
                    }
                }
                other => match RecoveryEvidenceKind::parse(other) {
                    Some(kind) => kinds.push(kind),
                    None => {
                        return Err(Error::invalid_input(
                            "cli_evidence_kind",
                            format!(
                                "`{other}` is not an evidence category: this build serves {}",
                                RecoveryEvidenceKind::ALL
                                    .map(RecoveryEvidenceKind::spell)
                                    .join(", ")
                            ),
                        ));
                    }
                },
            }
        }
        let mut selection = RecoveryEvidenceRequest::essential().with_kinds(kinds);
        if let Some(range) = &self.evidence_bci {
            let (start, end) = range.split_once("..").ok_or_else(|| {
                Error::invalid_input(
                    "cli_evidence_bci_range",
                    format!("`{range}` is not a driver bytecode range: write it `START..END`"),
                )
            })?;
            let bound = |text: &str| {
                text.trim().parse::<u32>().map_err(|_| {
                    Error::invalid_input(
                        "cli_evidence_bci_range",
                        format!("`{text}` is not a bytecode index of a driver range"),
                    )
                })
            };
            selection =
                selection.with_driver_bci_range(BytecodeRange::new(bound(start)?, bound(end)?));
        }
        Ok(selection)
    }
}

/// How the request's own load positions are declared.
///
/// The three provided policies build the declaration a caller would write by hand for the same
/// shape, in the library's one place (`EnvironmentRequest::build`): nothing here reads a Manifest,
/// activates a nested library or organizes a layout into roots.
#[derive(Debug, Args)]
pub(crate) struct EnvironmentArgs {
    /// The environment policy: `plain-jar` roots the snapshot's own root container at its own root,
    /// `single-class` roots one whole class file, and `explicit-classpath` takes the caller's own
    /// roots in the caller's own order.
    #[arg(long, value_enum, default_value = "plain-jar")]
    policy: Policy,
    /// One load position as a `LoadRoot` document (or `@FILE`), for `--policy explicit-classpath`;
    /// repeatable and ordered. A tree enumeration's own identity is what a root names.
    #[arg(long = "root", value_name = "JSON", action = ArgAction::Append)]
    roots: Vec<String>,
    /// All the load positions of `--policy explicit-classpath` as one JSON **array** of `LoadRoot`
    /// documents (or `@FILE` naming one), in the order the array states.
    ///
    /// This is the same declaration as a repeated `--root`, in the form that scales: an artifact whose
    /// tree holds tens of containers names them in one document instead of in tens of arguments. The
    /// two spellings cannot be mixed — a root list has one order, and two interleaved option lists
    /// have no single order to state — so naming both is a usage error.
    #[arg(
        long = "roots",
        value_name = "JSON",
        action = ArgAction::Append,
        conflicts_with = "roots"
    )]
    root_documents: Vec<String>,
    /// The JDK release the run targets.
    #[arg(long, default_value_t = 8)]
    release: u16,
    /// Whether the profile admits multi-release variants.
    #[arg(long = "multi-release", value_enum, default_value = "disabled")]
    multi_release: MultiRelease,
    /// The layout mode the profile declares.
    #[arg(long, value_enum, default_value = "generic")]
    layout: Layout,
    /// The runtime profile as a `RuntimeProfile` document (or `@FILE`), for a state the three
    /// friendly declarations cannot spell (`custom`, `unknown`).
    #[arg(
        long,
        value_name = "JSON",
        conflicts_with_all = ["release", "multi_release", "layout"]
    )]
    profile: Option<String>,
    /// The loader that owns the request's one domain.
    #[arg(long, default_value = "app")]
    loader: String,
    /// Explicit boot JAR/ZIP archive(s) mounted as the `ParentFirst` `"boot"` parent domain;
    /// repeatable and ordered. Never probes `JAVA_HOME` or auto-discovers host files.
    #[arg(
        long = "boot-jar",
        value_name = "PATH",
        action = ArgAction::Append,
        conflicts_with = "boot_jmods"
    )]
    boot_jars: Vec<PathBuf>,
    /// Explicit JDK `.jmod` archive(s) mounted as the `ParentFirst` `"boot"` parent domain under
    /// their `classes/` root; repeatable and ordered. Never probes `JAVA_HOME` or auto-discovers
    /// host files.
    #[arg(
        long = "boot-jmod",
        value_name = "PATH",
        action = ArgAction::Append,
        conflicts_with = "boot_jars"
    )]
    boot_jmods: Vec<PathBuf>,
}

impl EnvironmentArgs {
    pub(crate) fn has_boot_archives(&self) -> bool {
        !self.boot_jars.is_empty() || !self.boot_jmods.is_empty()
    }

    /// The load positions `--policy explicit-classpath` takes, in the order they were declared.
    ///
    /// Two spellings, one declaration: repeated single documents, or one document that is an array of
    /// them. Both hand the library the same `Vec<LoadRoot>` in the same order, and only one of them can
    /// be present (clap refuses the pair), so "the order the caller wrote" is a property of the
    /// request rather than of how this adapter happened to merge two lists.
    fn load_roots(&self) -> Result<Vec<LoadRoot>, Error> {
        let mut roots: Vec<LoadRoot> = Vec::new();
        for root in &self.roots {
            roots.push(parse_argument(root, "cli_root_json", "a load position")?);
        }
        for document in &self.root_documents {
            let declared: Vec<LoadRoot> =
                parse_argument(document, "cli_roots_json", "a list of load positions")?;
            roots.extend(declared);
        }
        Ok(roots)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
enum Policy {
    SingleClass,
    PlainJar,
    ExplicitClasspath,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
enum MultiRelease {
    Disabled,
    Enabled,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
enum Layout {
    Generic,
    War,
    SpringBoot,
}

/// Runs one task command and returns the process exit status.
pub fn run(command: Command) -> ExitCode {
    match dispatch(command) {
        Ok(Dispatched::Report(pair)) => {
            let (answer, session) = *pair;
            match session.deliver(&answer) {
                Ok(status) => status,
                Err(failure) => failure.exit(),
            }
        }
        Ok(Dispatched::Stream(status)) => status,
        Err(failure) => failure.exit(),
    }
}

/// What one dispatched command produced.
///
/// The two shapes are the two delivery forms of this crate: a report command produces an [`Answer`]
/// and keeps its [`Session`] so that the one document can be rendered, funded and written, while
/// `export` is a stream whose records were delivered as the library produced them — its status is
/// already decided by the time it returns, and there is no document left to render.
///
/// The report pair is boxed because it is two orders of magnitude larger than a status and is returned
/// once per process: a status does not have to carry a budget, an artifact and a parameter set around
/// with it.
enum Dispatched {
    Report(Box<(Answer, Session)>),
    Stream(ExitCode),
}

impl From<(Answer, Session)> for Dispatched {
    fn from(pair: (Answer, Session)) -> Self {
        Self::Report(Box::new(pair))
    }
}

/// One failed command: the status it exits with, and the document it writes to standard error.
///
/// A failure is not a report, so it never shares standard output with one: the exit status carries
/// the classification, and the document — the library's own `Error` beside the usage of the budget
/// the request ran under — says which code, message and dimension it was and what the request had
/// already cost.
///
/// The type crosses to the streaming `export` command's module, which classifies its own ends; its
/// fields do not, so the one document is still written here.
pub(crate) struct Failure {
    status: ExitCode,
    /// Boxed so a `Result` that carries a failure in its `Err` arm stays small: the error is the one
    /// part whose size is the library's, and a failure is written once and then dropped.
    error: Box<Error>,
    /// Boxed for the same reason: the usage snapshot is eighteen counts.
    usage: Box<UsageSnapshot>,
}

impl Failure {
    /// A refusal the CLI itself makes, with no cost to state: exit 2.
    fn refused_default(error: Error) -> Self {
        Self::refused(error, UsageSnapshot::default())
    }

    /// A request-level refusal: exit 2, beside whatever the request had cost.
    fn refused(error: Error, usage: UsageSnapshot) -> Self {
        Self {
            status: ExitCode::from(EXIT_USAGE),
            error: Box::new(error),
            usage: Box::new(usage),
        }
    }

    /// The document itself could not be written: exit 1.
    fn delivery(operation: &str, error: io::Error) -> Self {
        Self {
            status: ExitCode::from(EXIT_DELIVERY),
            error: Box::new(Error::Io {
                operation: operation.to_owned(),
                message: error.to_string(),
            }),
            usage: Box::new(UsageSnapshot::default()),
        }
    }

    /// A failure of the streaming `export` command: exit 2.
    ///
    /// The exit status is the one design decision 7 fixes for an input, infrastructure or I/O
    /// failure, and it is the same number a request-level refusal exits with. It is *not* 1: that is
    /// the report commands' "the one document could not be written", which is a different statement
    /// from "the stream ended because a record could not be", and the streaming command keeps the
    /// failure class even when a `final` record is already visible in the file.
    pub(crate) fn export_failed(error: Error, usage: UsageSnapshot) -> Self {
        Self {
            status: ExitCode::from(EXIT_USAGE),
            error: Box::new(error),
            usage: Box::new(usage),
        }
    }

    /// A stream that stopped before its scope did: exit 4.
    ///
    /// An unfinished stream is an incomplete result, not a failure of the input or of the output: the
    /// records it delivered stand, and the exit status says the run did not reach the end its `final`
    /// record would have confirmed.
    pub(crate) fn export_stopped(error: Error, usage: UsageSnapshot) -> Self {
        Self {
            status: ExitCode::from(EXIT_INCOMPLETE),
            error: Box::new(error),
            usage: Box::new(usage),
        }
    }

    /// Writes the failure document to standard error and returns the classification.
    fn exit(self) -> ExitCode {
        let response = ErrorResponse {
            status: "error",
            error: &self.error,
            usage: &self.usage,
        };
        let mut document = match serde_json::to_vec(&response) {
            Ok(document) => document,
            Err(_) => br#"{"status":"error"}"#.to_vec(),
        };
        document.push(b'\n');
        if let Err(error) = io::stderr().lock().write_all(&document) {
            eprintln!("jarde-cli: failed to write the error document to standard error: {error}");
        }
        self.status
    }
}

impl From<Error> for Failure {
    /// A refusal reported before a budget exists — a parameter document, a usage error.
    fn from(error: Error) -> Self {
        Self::refused(error, UsageSnapshot::default())
    }
}

/// One command's finished answer: the library's own document, the classification its own planes
/// state, and the JSON path of the text body it carries when it carries one.
struct Answer {
    document: Value,
    plane: Plane,
    body: Option<&'static [&'static str]>,
}

/// What the report's own execution planes state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Plane {
    /// Every plane the report publishes is `Complete`.
    Complete,
    /// The library bound several physical identities and ran nothing.
    Ambiguous,
    /// The report stopped: `Partial`, `Cancelled` or `Failed`, with whatever prefix it published.
    Incomplete,
    /// Source-tree only: the library execution already stopped on a budget.
    ///
    /// The exit is incomplete. A later refusal to fund the main document keeps that status.
    /// Other commands never bind this plane, so their unfunded documents stay usage refusals.
    BudgetStop,
}

impl Answer {
    /// The answer of a command whose library value is the report itself.
    fn report<T: Serialize>(report: &T, plane: Plane) -> Result<Self, Failure> {
        Ok(Self {
            document: document(report)?,
            plane,
            body: None,
        })
    }

    /// The answer of a command whose library value is an `OperationOutcome`.
    ///
    /// The document is the outcome's own serialization — the `outcome` tag included — so an
    /// ambiguity and an unfinished selection are reports a caller reads rather than error
    /// envelopes it has to decode.
    fn outcome<T: Serialize>(
        outcome: &OperationOutcome<T>,
        plane: impl FnOnce(&T) -> Plane,
    ) -> Result<Self, Failure> {
        let plane = match outcome {
            OperationOutcome::Performed(report) => plane(report),
            OperationOutcome::Ambiguous(_) => Plane::Ambiguous,
            OperationOutcome::Incomplete(_) => Plane::Incomplete,
        };
        Ok(Self {
            document: document(outcome)?,
            plane,
            body: None,
        })
    }

    fn exit(&self) -> ExitCode {
        match self.plane {
            Plane::Complete => ExitCode::from(EXIT_COMPLETE),
            Plane::Ambiguous => ExitCode::from(EXIT_AMBIGUOUS),
            Plane::Incomplete | Plane::BudgetStop => ExitCode::from(EXIT_INCOMPLETE),
        }
    }
}

/// One opened request's working state: the engine, the artifact it opened, the scope the caller
/// declared and the budget that is funding it.
///
/// Every task command starts from these four values, and they are built in exactly one place. A
/// report command keeps them beside its own rendering parameters in a [`Session`]; the streaming
/// `export` command keeps them alone, because it writes every record as the library produces it
/// instead of rendering a document and so has no rendering parameters to carry.
pub(crate) struct Opened {
    pub(crate) engine: Engine,
    pub(crate) snapshot: ArtifactSnapshot,
    pub(crate) scope: PhysicalScope,
    pub(crate) budget: Budget,
}

impl Opened {
    /// Opens one artifact under the single-request task budget the parameters declare.
    pub(crate) fn open(
        input: &Path,
        scope: Option<&str>,
        overrides: &[String],
    ) -> Result<Self, Failure> {
        let overrides = budget_overrides(overrides)?;
        let budget = task_budget(&overrides)?;
        Self::open_with_budget(input, scope, budget)
    }

    /// Opens one artifact under the single-request task budget with bounded retention attached for
    /// explicit `--boot-jar` / `--boot-jmod` runs.
    pub(crate) fn open_with_boot(
        input: &Path,
        scope: Option<&str>,
        overrides: &[String],
    ) -> Result<Self, Failure> {
        let overrides = budget_overrides(overrides)?;
        let budget = crate::export::task_cli_boot_budget(&overrides)
            .map_err(|error| Failure::refused(error, UsageSnapshot::default()))?;
        Self::open_with_budget(input, scope, budget)
    }

    /// Opens one artifact under the whole-artifact bulk budget (with bounded retention) and any
    /// caller `--budget` overrides applied on top.
    pub(crate) fn open_bulk(
        input: &Path,
        scope: Option<&str>,
        overrides: &[String],
    ) -> Result<Self, Failure> {
        let overrides = budget_overrides(overrides)?;
        let budget = crate::export::bulk_cli_budget(&overrides)
            .map_err(|error| Failure::refused(error, UsageSnapshot::default()))?;
        Self::open_with_budget(input, scope, budget)
    }

    fn open_with_budget(
        input: &Path,
        scope: Option<&str>,
        mut budget: Budget,
    ) -> Result<Self, Failure> {
        let engine = Engine::new();
        let opened = engine.open(ArtifactInput::Path(input.to_path_buf()), &mut budget);
        let snapshot = opened.map_err(|error| Failure::refused(error, budget.usage()))?;
        let scope = match scope {
            Some(document) => parse_argument(document, "cli_scope_json", "the physical scope")?,
            None => PhysicalScope::SnapshotAll,
        };
        Ok(Self {
            engine,
            snapshot,
            scope,
            budget,
        })
    }
}

/// One opened request: the artifact, the scope, the budget and the caller's own parameters.
struct Session {
    engine: Engine,
    snapshot: ArtifactSnapshot,
    scope: PhysicalScope,
    budget: Budget,
    common: Common,
    /// Source-tree creates its named report with `create_new`. Other commands replace.
    exclusive_output: bool,
}

impl Session {
    /// Opens one artifact under the task budget the parameters declare.
    fn open(common: Common) -> Result<Self, Failure> {
        let opened = Opened::open(&common.input, common.scope.as_deref(), &common.budget)?;
        Ok(Self {
            engine: opened.engine,
            snapshot: opened.snapshot,
            scope: opened.scope,
            budget: opened.budget,
            common,
            exclusive_output: false,
        })
    }

    /// Opens one artifact under the single-request task budget, attaching bounded retention only
    /// when explicit `--boot-jar` / `--boot-jmod` archives are declared.
    fn open_for_boot(common: Common, has_boot: bool) -> Result<Self, Failure> {
        let opened = if has_boot {
            Opened::open_with_boot(&common.input, common.scope.as_deref(), &common.budget)?
        } else {
            Opened::open(&common.input, common.scope.as_deref(), &common.budget)?
        };
        Ok(Self {
            engine: opened.engine,
            snapshot: opened.snapshot,
            scope: opened.scope,
            budget: opened.budget,
            common,
            exclusive_output: false,
        })
    }

    /// Opens one artifact under the whole-artifact bulk budget (with bounded retention).
    fn open_bulk(common: Common) -> Result<Self, Failure> {
        let opened = Opened::open_bulk(&common.input, common.scope.as_deref(), &common.budget)?;
        Ok(Self {
            engine: opened.engine,
            snapshot: opened.snapshot,
            scope: opened.scope,
            budget: opened.budget,
            common,
            exclusive_output: false,
        })
    }

    fn bind_environment(
        &mut self,
        declaration: &Declaration,
    ) -> Result<(EnvironmentRequest, Vec<ArtifactSnapshot>), Failure> {
        declaration
            .bind_with_boot(&self.engine, &self.snapshot, &self.scope, &mut self.budget)
            .map_err(|error| Failure::refused(error, self.budget.usage()))
    }

    /// One library call, with the budget's own usage attached to a refusal.
    ///
    /// A refusal that happens after the artifact was opened is stated beside what the request had
    /// already cost, exactly as the legacy path's failures are: the error document then says both
    /// what went wrong and what it had spent.
    fn call<T>(
        &mut self,
        call: impl FnOnce(&Engine, &ArtifactSnapshot, &mut Budget) -> jarde::Result<T>,
    ) -> Result<T, Failure> {
        let result = call(&self.engine, &self.snapshot, &mut self.budget);
        result.map_err(|error| Failure::refused(error, self.budget.usage()))
    }

    /// Renders, funds and writes this command's document.
    ///
    /// The document is serialized once, funded once and written once, whichever destination carries
    /// it: a refused charge leaves both standard output and a named output file untouched, so a
    /// budget stop is visible in the report's own planes rather than in a half-written document.
    fn deliver(mut self, answer: &Answer) -> Result<ExitCode, Failure> {
        let rendering = match self.common.format {
            Format::Json => Rendering::Json(document_bytes(&answer.document)?),
            Format::Text => render_text(&answer.document, answer.body),
        };
        let rendered = rendering.document();
        let length = u64::try_from(rendered.len()).map_err(|_| {
            Failure::refused_default(Error::invalid_input(
                "cli_document_length",
                "the rendered document does not fit a budget count",
            ))
        })?;
        let funded = self
            .budget
            .check(CountedBudgetDimension::OutputBytes, length)
            .and_then(|()| {
                self.budget
                    .charge(CountedBudgetDimension::OutputBytes, length)
            });
        if let Err(error) = funded {
            // `Budget::check` polls first. An exhausted `OutputBytes` count reports the remaining
            // allowance and nothing about the library run, so the plane bound before this charge
            // is what decides the status. Only a source-tree budget stop stays incomplete; every
            // other unfunded document remains a usage refusal.
            let mut failure = Failure::refused(error, self.budget.usage());
            if matches!(answer.plane, Plane::BudgetStop) {
                failure.status = answer.exit();
            }
            return Err(failure);
        }
        match &self.common.output {
            Some(path) if self.exclusive_output => write_new_output(path, rendered)?,
            Some(path) => write_file(path, rendered)?,
            None => write_stream(&mut io::stdout().lock(), "cli_write_stdout", rendered)?,
        }
        if let Rendering::Text { bookkeeping, .. } = &rendering {
            write_stream(&mut io::stderr().lock(), "cli_write_stderr", bookkeeping)?;
        }
        Ok(answer.exit())
    }
}

/// The document one command writes, before it is written.
enum Rendering {
    Json(Vec<u8>),
    Text {
        content: Vec<u8>,
        bookkeeping: Vec<u8>,
    },
}

impl Rendering {
    /// The bytes the named destination — standard output or `--output` — receives.
    fn document(&self) -> &[u8] {
        match self {
            Self::Json(bytes) | Self::Text { content: bytes, .. } => bytes,
        }
    }
}

fn dispatch(command: Command) -> Result<Dispatched, Failure> {
    match command {
        Command::ListClasses(args) => Ok(list_classes(args)?.into()),
        Command::ListMembers(args) => Ok(list_members(args)?.into()),
        Command::References(args) => Ok(references(args)?.into()),
        Command::ClassView(args) => Ok(class_view(args)?.into()),
        Command::Disassemble(args) => Ok(disassemble(args)?.into()),
        Command::Recover(args) => Ok(recover(args)?.into()),
        Command::ClassSource(args) => Ok(class_source(args)?.into()),
        Command::Export(args) => crate::export::run(args).map(Dispatched::Stream),
        Command::Composite(args) => Ok(composite(args)?.into()),
        Command::SourceTree(args) => Ok(source_tree(args)?.into()),
        Command::Focus(args) => Ok(focus(args)?.into()),
    }
}

fn list_classes(args: ListClasses) -> Result<(Answer, Session), Failure> {
    let ListClasses {
        common,
        evidence,
        prefix,
        package,
        contains,
        match_basis,
        offset,
        limit,
    } = args;
    let use_filtered = prefix.is_some()
        || package.is_some()
        || contains.is_some()
        || limit.is_some()
        || offset != 0
        || match_basis == MatchBasisArg::Declared;
    let mut session = Session::open(common)?;
    let scope = session.scope.clone();
    let answer = if use_filtered {
        let filter = ClassListingFilter {
            prefix,
            package,
            contains,
            match_basis: match_basis.into_library(),
        };
        let page = ClassListingPage { offset, limit };
        match evidence {
            Evidence::Candidates => {
                let report = session.call(|engine, snapshot, budget| {
                    engine.list_class_candidates_filtered(snapshot, &scope, &filter, &page, budget)
                })?;
                Answer::report(&report, plane_of(&report.execution))?
            }
            Evidence::Declarations => {
                let report = session.call(|engine, snapshot, budget| {
                    engine
                        .list_class_declarations_filtered(snapshot, &scope, &filter, &page, budget)
                })?;
                Answer::report(&report, plane_of(&report.execution))?
            }
        }
    } else {
        match evidence {
            Evidence::Candidates => {
                let report = session.call(|engine, snapshot, budget| {
                    engine.list_class_candidates(snapshot, &scope, budget)
                })?;
                Answer::report(&report, plane_of(&report.execution))?
            }
            Evidence::Declarations => {
                let report = session.call(|engine, snapshot, budget| {
                    engine.list_class_declarations(snapshot, &scope, budget)
                })?;
                Answer::report(&report, plane_of(&report.execution))?
            }
        }
    };
    Ok((answer, session))
}

fn list_members(args: ListMembers) -> Result<(Answer, Session), Failure> {
    let ListMembers { common, definition } = args;
    // The parameter is read before the artifact is opened: a request that names its target in a
    // document this adapter cannot read never becomes a read of anything.
    let definition: PhysicalDefinitionId = parse_argument(
        &definition,
        "cli_definition_json",
        "the definition identity",
    )?;
    let mut session = Session::open(common)?;
    let report = session
        .call(|engine, snapshot, budget| engine.list_members(snapshot, &definition, budget))?;
    let answer = Answer::report(&report, plane_of(&report.execution))?;
    Ok((answer, session))
}

fn references(args: References) -> Result<(Answer, Session), Failure> {
    let References {
        common,
        class_name,
        member,
        member_name,
        descriptor,
        relation,
        consumers,
        max_items,
    } = args;
    let mut session = Session::open(common)?;
    let request = QueryRequest {
        relation: relation.into_query(),
        target: QueryTarget::Symbol {
            value: symbol(
                &class_name,
                member,
                member_name.as_deref(),
                descriptor.as_deref(),
            )?,
        },
        // The adapter binds the one thing it owns — the snapshot it opened — and the caller declares
        // the scope it wants scanned. Validation, relation dispatch, paging and coverage all stay in
        // the library, so no result is filtered or re-scanned here.
        physical: PhysicalView {
            snapshot: session.snapshot.id().clone(),
            scope: session.scope.clone(),
        },
        consumers: consumer_schema(&consumers)?,
        max_items,
        cursor: None,
    };
    let report =
        session.call(|engine, snapshot, budget| engine.query(snapshot, &request, budget))?;
    // The grouping is the library's own reorganization of that one report: its planes stay the
    // scan's, and no finding is renamed, dropped or completed by this adapter.
    let grouping = ReferenceGrouping::from_query(report);
    let plane = match &grouping.source {
        ReferenceSource::Query { execution, .. }
        | ReferenceSource::Declaration { execution, .. } => plane_of(execution),
    };
    let answer = Answer::report(&grouping, plane)?;
    Ok((answer, session))
}

fn composite(args: Composite) -> Result<(Answer, Session), Failure> {
    let Composite {
        common,
        class_name,
        member,
        member_name,
        descriptor,
        relation,
        consumers,
        max_items,
        resolve,
        dispatch,
        recover_mode,
        recover_target,
        source_target,
        projection_policy,
        cursor,
        environment,
        evidence,
    } = args;
    if recover_mode.is_none() && source_target.is_some() {
        return Err(Failure::refused_default(Error::invalid_input(
            "cli_source_target_without_recovery",
            "`--source-target` requires `--recover-mode`; Stage 1/2 queries never select a Java \
             source target",
        )));
    }
    if dispatch && !resolve {
        return Err(Failure::refused_default(Error::invalid_input(
            "cli_dispatch_without_resolve",
            "`--dispatch` requires `--resolve`",
        )));
    }
    let parsed_cursor: Option<CompositeQueryCursor> = match cursor {
        Some(raw) => Some(parse_argument(
            &raw,
            "cli_composite_cursor_json",
            "the composite query cursor",
        )?),
        None => None,
    };
    let consumers_schema = consumer_schema(&consumers)?;
    let target_symbol = symbol(
        &class_name,
        member,
        member_name.as_deref(),
        descriptor.as_deref(),
    )?;
    let needs_env = resolve || recover_mode.is_some();
    if !needs_env && environment.has_boot_archives() {
        return Err(Failure::refused_default(Error::invalid_input(
            "cli_boot_without_environment",
            "`--boot-jar` and `--boot-jmod` require `--resolve` or `--recover-mode`; Stage 1 \
             structural queries do not construct a resolution environment",
        )));
    }
    let declaration = if needs_env {
        Some(environment.declaration()?)
    } else {
        None
    };
    let recovery = match recover_mode {
        Some(mode) => {
            let st = SourceTarget::new(source_target.unwrap_or(8))?;
            let ev = evidence.selection()?;
            Some(CompositeRecoveryStage {
                mode: match mode {
                    RecoverModeArg::Method => CompositeSourceMode::Method,
                    RecoverModeArg::ClassSource => CompositeSourceMode::ClassSource,
                },
                target: match recover_target {
                    RecoverTargetArg::Enclosing => CompositeRecoveryTarget::Enclosing,
                    RecoverTargetArg::ResolvedTarget => CompositeRecoveryTarget::ResolvedTarget,
                },
                source_target: st,
                projection_policy: match projection_policy {
                    ProjectionPolicyArg::Standard => CompositeProjectionPolicy::Standard,
                    ProjectionPolicyArg::PreserveExplicitCasts => {
                        CompositeProjectionPolicy::PreserveExplicitCasts
                    }
                },
                evidence: ev,
                limits: None,
            })
        }
        None => None,
    };
    let has_boot = declaration
        .as_ref()
        .is_some_and(Declaration::has_boot_archives);
    let mut session = Session::open_for_boot(common, has_boot)?;
    let (bound_env, content) = match &declaration {
        Some(decl) => {
            let (env, content) = session.bind_environment(decl)?;
            (Some(env), content)
        }
        None => (None, vec![session.snapshot.clone()]),
    };
    let resolution = if resolve {
        Some(CompositeResolutionStage {
            dispatch: if dispatch {
                Some(DispatchScope {
                    scope: session.scope.clone(),
                    consumers: consumers_schema.clone(),
                })
            } else {
                None
            },
            limits: None,
        })
    } else {
        None
    };
    let request = CompositeQueryRequest {
        query: QueryRequest {
            relation: relation.into_query(),
            target: QueryTarget::Symbol {
                value: target_symbol,
            },
            physical: PhysicalView {
                snapshot: session.snapshot.id().clone(),
                scope: session.scope.clone(),
            },
            consumers: consumers_schema,
            max_items,
            cursor: None,
        },
        stage1_limits: None,
        environment: bound_env,
        resolution,
        recovery,
        cursor: parsed_cursor,
    };
    let report = session
        .call(|engine, _snapshot, budget| engine.composite_query(&content, &request, budget))?;
    let answer = Answer::report(&report, plane_of(&report.execution))?;
    Ok((answer, session))
}

fn source_tree(args: SourceTree) -> Result<(Answer, Session), Failure> {
    let SourceTree {
        common,
        source,
        environment,
        output_dir,
        copy_resources,
        path_policy,
        manifest: manifest_path,
        jobs,
        style,
    } = args;
    let source_target = source.target()?;
    let declaration = environment.declaration()?;
    let workers = crate::export::jobs_requested(&jobs)?;
    let mut session = Session::open_bulk(common)?;
    // The named report and the auxiliary manifest are both exclusive creates. The shared
    // `--output` sink still replaces for every other command.
    session.exclusive_output = true;
    let (env_request, content) = session.bind_environment(&declaration)?;
    let class_limits = task_limits(&[])?;
    let request = SourceTreeRequest {
        source_target,
        environment: env_request,
        copy_resources,
        path_policy: match path_policy {
            SourceTreePathPolicyArg::DisambiguatePhysical => {
                SourceTreePathPolicy::DisambiguatePhysical
            }
            SourceTreePathPolicyArg::RefuseCollision => SourceTreePathPolicy::RefuseCollision,
        },
        workers,
        class_limits: Some(class_limits),
        style: match style {
            EmissionStyleArg::Ergonomic => EmissionStyle::Ergonomic,
            EmissionStyleArg::Canonical => EmissionStyle::Canonical,
        },
    };
    // The library owns the delivery: it writes the whole tree first, so a `--manifest` path inside
    // a directory the tree creates is a legal request. The manifest file is an auxiliary copy the
    // CLI writes afterwards with `create_new`: an existing path is refused and left as it is; a
    // file this run created but could not finish writing is removed. The tree is not rolled back.
    let manifest = session.call(|engine, _snapshot, budget| {
        engine.export_source_tree(&content, &request, &output_dir, budget)
    })?;
    // Bind the library execution before the main document is funded. A budget stop is not the
    // same plane as every other incomplete report: the shared delivery path must not turn it
    // into a usage error when the document itself cannot be charged.
    let answer = Answer::report(&manifest, source_tree_plane(&manifest.execution))?;
    if let Some(path) = manifest_path {
        let aux = aux_manifest(&path, &answer.document)
            .map_err(|err| Failure::refused(err, session.budget.usage()));
        if let Err(failure) = aux {
            // The report stands on its own: deliver it as on success, then report the auxiliary
            // failure. A failure of that delivery is the primary one and wins.
            return Err(match session.deliver(&answer) {
                Ok(_) => failure,
                Err(delivery) => delivery,
            });
        }
    }
    Ok((answer, session))
}

fn focus(args: Focus) -> Result<(Answer, Session), Failure> {
    let Focus {
        common,
        source,
        environment,
        class_name,
        method,
        descriptor,
        direction,
        include_same_class,
        include_external,
        depth,
        max_classes,
        max_boundary,
        recover,
        style,
        output_dir,
        manifest: manifest_path,
    } = args;
    if descriptor.is_some() && method.is_none() {
        return Err(Failure::refused(
            Error::invalid_input(
                "cli_focus_descriptor_without_method",
                "`--descriptor` requires `--method`",
            ),
            UsageSnapshot::default(),
        ));
    }
    let source_target = source.target()?;
    let declaration = environment.declaration()?;
    let internal_name = class_name_query(&class_name).internal_name().clone();
    let seed = match method {
        Some(name) => FocusSeed::Method {
            owner: internal_name,
            name: jvm_bytes(&name),
            descriptor: descriptor.as_deref().map(jvm_bytes),
        },
        None => FocusSeed::ClassName { internal_name },
    };
    let mut strategies = match direction {
        FocusDirectionArg::Foreground => vec![
            FocusStrategy::Hierarchy { depth },
            FocusStrategy::OutgoingCalls { depth },
        ],
        FocusDirectionArg::Hierarchy => vec![FocusStrategy::Hierarchy { depth }],
        FocusDirectionArg::Outgoing => vec![FocusStrategy::OutgoingCalls { depth }],
        FocusDirectionArg::Incoming => vec![FocusStrategy::IncomingRefs { depth }],
        FocusDirectionArg::Both => vec![
            FocusStrategy::Hierarchy { depth },
            FocusStrategy::OutgoingCalls { depth },
            FocusStrategy::IncomingRefs { depth },
        ],
        FocusDirectionArg::Package => vec![
            FocusStrategy::Hierarchy { depth },
            FocusStrategy::SamePackage,
        ],
    };
    if include_same_class {
        strategies.push(FocusStrategy::SameClassRefs);
    }
    if include_external {
        strategies.push(FocusStrategy::ExternalSymbols);
    }
    let recovery = match recover {
        FocusRecoveryArg::None => FocusRecoveryMode::None,
        FocusRecoveryArg::Methods => FocusRecoveryMode::CoreMethodsOnly,
        FocusRecoveryArg::Classes => FocusRecoveryMode::CoreClasses,
    };
    let style = match style {
        EmissionStyleArg::Ergonomic => EmissionStyle::Ergonomic,
        EmissionStyleArg::Canonical => EmissionStyle::Canonical,
    };
    let mut session = Session::open_bulk(common)?;
    let (env_request, content) = session.bind_environment(&declaration)?;
    let window = FocusWindow {
        seed,
        strategies,
        recovery,
        source_target,
        style,
        budget: FocusWindowBudget {
            max_core_classes: max_classes.max(1),
            max_boundary_classes: max_boundary,
            max_depth: depth.max(1),
        },
    };
    let mut focus_session = FocusSession::new(
        env_request,
        FocusSessionConfig {
            auto_warm_bloom_on_query: false,
            ..FocusSessionConfig::default()
        },
    );
    let answer = if let Some(out_dir) = output_dir {
        let mut export_report = session.call(|engine, _snapshot, budget| {
            focus_session.export_hot_region(engine, &content, &window, &out_dir, budget)
        })?;
        let default_manifest = out_dir.join("focus_manifest.json");
        let target_manifest = manifest_path.as_ref().unwrap_or(&default_manifest);
        export_report.manifest_path = Some(target_manifest.display().to_string());
        let answer = Answer::report(
            &export_report,
            source_tree_plane(&export_report.report.execution),
        )?;
        let aux = aux_manifest(target_manifest, &answer.document)
            .map_err(|err| Failure::refused(err, session.budget.usage()));
        if let Err(failure) = aux {
            return Err(match session.deliver(&answer) {
                Ok(_) => failure,
                Err(delivery) => delivery,
            });
        }
        answer
    } else {
        let report = session.call(|engine, _snapshot, budget| {
            focus_session.focus(engine, &content, &window, budget)
        })?;
        let answer = Answer::report(&report, source_tree_plane(&report.execution))?;
        if let Some(path) = manifest_path {
            let aux = aux_manifest(&path, &answer.document)
                .map_err(|err| Failure::refused(err, session.budget.usage()));
            if let Err(failure) = aux {
                return Err(match session.deliver(&answer) {
                    Ok(_) => failure,
                    Err(delivery) => delivery,
                });
            }
        }
        answer
    };
    Ok((answer, session))
}

/// Writes the auxiliary `--manifest` copy of an already delivered source-tree report.
///
/// Returns the error of a refused or unfinished auxiliary write; the caller decides what the
/// report itself does. Only a file this call created is removed again, and only when its content
/// could not be written completely.
fn aux_manifest(path: &Path, document: &Value) -> Result<(), Error> {
    let json = serde_json::to_vec_pretty(document).map_err(|err| {
        Error::invalid_input(
            "cli_source_tree_manifest_encode",
            format!("serialize source-tree manifest: {err}"),
        )
    })?;
    let mut file = File::create_new(path).map_err(|err| {
        Error::invalid_input(
            "cli_source_tree_manifest_create",
            format!("create manifest `{}`: {err}", path.display()),
        )
    })?;
    if let Err(err) = file.write_all(&json).and_then(|()| file.flush()) {
        drop(file);
        let _ = std::fs::remove_file(path);
        return Err(Error::invalid_input(
            "cli_source_tree_manifest_write",
            format!("write/flush manifest `{}`: {err}", path.display()),
        ));
    }
    Ok(())
}

fn class_view(args: ClassView) -> Result<(Answer, Session), Failure> {
    let ClassView {
        common,
        class_name,
        definition,
        body,
        body_method,
    } = args;
    let class = match (class_name, definition) {
        (Some(name), None) => ClassRef::Name {
            class: class_name_query(&name),
        },
        (None, Some(definition)) => ClassRef::Definition {
            definition: parse_argument(
                &definition,
                "cli_definition_json",
                "the definition identity",
            )?,
        },
        (Some(_), Some(_)) => {
            return Err(Failure::refused_default(Error::invalid_input(
                "cli_target_conflict",
                "name the class with `--class-name` or with `--definition`, not both",
            )));
        }
        (None, None) => {
            return Err(Failure::refused_default(Error::invalid_input(
                "cli_target_missing",
                "name the class with `--class-name` or with `--definition`",
            )));
        }
    };
    let mut bodies = Vec::new();
    for spec in &body {
        bodies.push(body_spec(spec));
    }
    for identity in &body_method {
        bodies.push(BodyRef::Method {
            method: parse_argument(identity, "cli_body_json", "the body identity")?,
        });
    }
    let request = ClassViewRequest { class, bodies };
    let mut session = Session::open(common)?;
    let scope = session.scope.clone();
    let outcome = session
        .call(|engine, snapshot, budget| engine.class_view(snapshot, &scope, &request, budget))?;
    let answer = Answer::outcome(&outcome, class_view_plane)?;
    Ok((answer, session))
}

const DISASSEMBLE_TEXT: &[&str] = &["text"];

fn disassemble(args: Disassemble) -> Result<(Answer, Session), Failure> {
    let Disassemble {
        common,
        class,
        method,
        descriptor,
    } = args;
    let class = class_argument(&class)?;
    let method_name = jvm_bytes(&method);
    let descriptor = descriptor.as_deref().map(jvm_bytes);
    let mut session = Session::open(common)?;
    let scope = session.scope.clone();
    let outcome = session.call(|engine, snapshot, budget| {
        engine.disassemble_method(
            snapshot,
            &scope,
            &class,
            &method_name,
            descriptor.as_ref(),
            budget,
        )
    })?;
    let mut answer = Answer::outcome(&outcome, method_disassembly_plane)?;
    answer.body = Some(DISASSEMBLE_TEXT);
    Ok((answer, session))
}

fn recover(args: Recover) -> Result<(Answer, Session), Failure> {
    let Recover {
        source,
        common,
        method,
        class_name,
        method_name,
        descriptor,
        style,
        environment,
        evidence,
    } = args;
    let method = match (method, class_name, method_name) {
        (Some(identity), None, None) => MethodRef::Method {
            method: parse_argument(&identity, "cli_method_json", "the method identity")?,
        },
        (None, Some(class), Some(name)) => MethodRef::Name {
            class: class_name_query(&class),
            name: jvm_bytes(&name),
            descriptor: descriptor.as_deref().map(jvm_bytes),
        },
        (Some(_), _, _) => {
            return Err(Failure::refused_default(Error::invalid_input(
                "cli_target_conflict",
                "name the method with `--method` or with `--class-name`/`--method-name`, not both",
            )));
        }
        (None, _, _) => {
            return Err(Failure::refused_default(Error::invalid_input(
                "cli_target_missing",
                "name the method with `--method`, or with `--class-name` and `--method-name`",
            )));
        }
    };
    let source_target = source.target()?;
    let declaration = environment.declaration()?;
    let style = style.into_library();
    let mut session = Session::open_for_boot(common, declaration.has_boot_archives())?;
    let (env_request, content) = session.bind_environment(&declaration)?;
    let request = MethodOperationRequest {
        method,
        // The snapshot and scope bound here are the ones this invocation opened, like every other
        // content binding this adapter makes; the policy, the profile and the loader are the caller's.
        environment: env_request,
    };
    // The selection this invocation states — `essential` unless the caller named categories — is
    // propagated verbatim: the adapter chooses no default of its own.
    let evidence = evidence.selection()?;
    let outcome = session.call(|engine, _snapshot, budget| {
        engine.recover_target_with_style(
            &content,
            source_target,
            &request,
            style,
            &evidence,
            budget,
        )
    })?;
    let mut answer = Answer::outcome(&outcome, method_recovery_plane)?;
    answer.body = Some(RECOVERED_BODY);
    Ok((answer, session))
}

/// The one class-level text a class-source report carries: the assembled Java source.
///
/// Like [`RECOVERED_BODY`], it is a *field path*, so the text rendering writes exactly the value the
/// JSON document holds under `text` and everything else the report publishes becomes bookkeeping.
const CLASS_SOURCE_TEXT: &[&str] = &["text"];

fn class_source(args: ClassSource) -> Result<(Answer, Session), Failure> {
    let ClassSource {
        source,
        common,
        class,
        style,
        environment,
        evidence,
    } = args;
    // The parameter is read before the artifact is opened, as in every other command: a value this
    // adapter cannot read never becomes a read of anything.
    let class = class_argument(&class)?;
    let source_target = source.target()?;
    let declaration = environment.declaration()?;
    let style = style.into_library();
    let mut session = Session::open_for_boot(common, declaration.has_boot_archives())?;
    let (env_request, content) = session.bind_environment(&declaration)?;
    let request = ClassSourceRequest {
        source_target,
        class,
        // The snapshot and scope bound here are the ones this invocation opened, like every other
        // content binding this adapter makes; the policy, the profile and the loader are the caller's.
        environment: env_request,
    };
    // A default canonical class-source query publishes provenance-backed derived ranges, so it
    // requests the source map those ranges need. An ergonomic query without explicit `--evidence`
    // stays `essential` (never attaching `SourceMap`), while explicit `--evidence source_map`
    // flows through to the library's conflict check.
    let default_evidence = evidence.evidence.is_empty();
    let mut selected_evidence = evidence.selection()?;
    if default_evidence && style == EmissionStyle::Canonical {
        selected_evidence = selected_evidence.with_kind(RecoveryEvidenceKind::SourceMap);
    }
    let outcome = session.call(|engine, _snapshot, budget| {
        engine.class_source_with_style(&content, &request, style, &selected_evidence, budget)
    })?;
    let mut answer = Answer::outcome(&outcome, class_source_plane)?;
    answer.body = Some(CLASS_SOURCE_TEXT);
    Ok((answer, session))
}

/// One `--class` parameter: a name, or the identity document a listing printed.
///
/// The rule is the value's first byte: a definition identity is a JSON document (or `@FILE` naming
/// one), and every other value is a name in either accepted spelling. A name is never parsed as a
/// document and a document is never read as a name, so neither can silently become the other.
fn class_argument(value: &str) -> Result<ClassRef, Error> {
    if value.starts_with('{') || value.starts_with('@') {
        return Ok(ClassRef::Definition {
            definition: parse_argument(value, "cli_definition_json", "the definition identity")?,
        });
    }
    Ok(ClassRef::Name {
        class: class_name_query(value),
    })
}

/// One budget override named by its `dimension=limit` spelling.
///
/// The library owns the closed dimension set and the zero check, so an override this adapter would
/// have to re-decide is never re-decided here: an unknown name or a zero limit is refused with the
/// library's own code and message.
fn budget_overrides(values: &[String]) -> Result<Vec<BudgetOverride>, Error> {
    let mut overrides = Vec::new();
    for value in values {
        let Some((dimension, limit)) = value.split_once('=') else {
            return Err(Error::invalid_input(
                "cli_budget_override",
                format!("`{value}` is not a `dimension=limit` override"),
            ));
        };
        let limit: u64 = limit.trim().parse().map_err(|error| {
            Error::invalid_input("cli_budget_override", format!("`{value}`: {error}"))
        })?;
        overrides.push(BudgetOverride::new(dimension.trim(), limit)?);
    }
    Ok(overrides)
}

/// One JSON-valued parameter: the document itself, or `@FILE` naming a file that holds it.
fn read_argument(value: &str, what: &str) -> Result<String, Error> {
    match value.strip_prefix('@') {
        None => Ok(value.to_owned()),
        Some(path) => std::fs::read_to_string(path).map_err(|error| Error::Io {
            operation: "cli_read_argument".to_owned(),
            message: format!("{what}: `{path}`: {error}"),
        }),
    }
}

fn parse_argument<T: DeserializeOwned>(value: &str, code: &str, what: &str) -> Result<T, Error> {
    let text = read_argument(value, what)?;
    serde_json::from_str(&text).map_err(|error| {
        Error::invalid_input(
            code,
            format!("{what} is not the document this parameter takes: {error}"),
        )
    })
}

/// One class name in the spelling the caller used.
///
/// A name containing `/` is the class file's own internal name; anything else is source-style
/// dotted. The rule is input parsing, not a second name model: both spellings hand the library the
/// `ClassNameQuery` it defines, and the query's own `internal_name` is what a scan matches bytes
/// against.
fn class_name_query(spelling: &str) -> ClassNameQuery {
    if spelling.contains('/') {
        ClassNameQuery::internal(spelling)
    } else {
        ClassNameQuery::dotted(spelling)
    }
}

fn jvm_bytes(text: &str) -> JvmBytes {
    JvmBytes::from_unicode(text)
}

/// One body reference the `--body` spelling states: `name`, or `name(descriptor)`.
fn body_spec(spec: &str) -> BodyRef {
    match spec.split_once('(') {
        None => BodyRef::Name {
            name: jvm_bytes(spec),
            descriptor: None,
        },
        Some((name, descriptor)) => BodyRef::Name {
            name: jvm_bytes(name),
            descriptor: Some(jvm_bytes(&format!("({descriptor}"))),
        },
    }
}

/// The symbol one reference request names.
fn symbol(
    class_name: &str,
    member: MemberKind,
    name: Option<&str>,
    descriptor: Option<&str>,
) -> Result<SymbolRef, Error> {
    let owner = class_name_query(class_name).internal_name().clone();
    let member_bytes = |what: &str| -> Result<(JvmBytes, JvmBytes), Error> {
        match (name, descriptor) {
            (Some(name), Some(descriptor)) => Ok((jvm_bytes(name), jvm_bytes(descriptor))),
            _ => Err(Error::invalid_input(
                "cli_member_target_missing",
                format!(
                    "a {what} target names `--member-name` and `--descriptor`: the scan matches the \
                     symbol's own bytes, and a missing descriptor is not a wildcard"
                ),
            )),
        }
    };
    match member {
        MemberKind::Class => {
            if name.is_some() || descriptor.is_some() {
                return Err(Error::invalid_input(
                    "cli_member_target_conflict",
                    "a class target names `--class-name` alone: drop `--member-name` and \
                     `--descriptor`",
                ));
            }
            Ok(SymbolRef::Class { owner })
        }
        MemberKind::Method => {
            let (name, descriptor) = member_bytes("method")?;
            Ok(SymbolRef::Method {
                owner,
                name,
                descriptor,
            })
        }
        MemberKind::Field => {
            let (name, descriptor) = member_bytes("field")?;
            Ok(SymbolRef::Field {
                owner,
                name,
                descriptor,
            })
        }
    }
}

/// The consumer schema one reference scan declares from its `--consumer` categories.
fn consumer_schema(kinds: &[String]) -> Result<ConsumerSchema, Error> {
    if kinds.is_empty() {
        return Err(Error::invalid_input(
            "cli_consumer_kinds_missing",
            "a reference scan declares at least one `--consumer` category: the engine serves no \
             implicit set, and a scan that named none would be a coverage claim nobody asked for",
        ));
    }
    let mut parsed = Vec::new();
    for kind in kinds {
        // The category names are the library's own serde spelling, so no second vocabulary of
        // consumer kinds exists here to drift from the engine's.
        let kind: ConsumerKind =
            serde_json::from_value(Value::String(kind.clone())).map_err(|_| {
                Error::invalid_input(
                    "cli_consumer_kind_unknown",
                    format!("`{kind}` is not a consumer category this engine names"),
                )
            })?;
        parsed.push(kind);
    }
    Ok(ConsumerSchema::new(CONSUMER_SCHEMA_VERSION, parsed))
}

#[derive(Clone, Debug)]
enum BootArchives {
    None,
    Jars(Vec<PathBuf>),
    Jmods(Vec<PathBuf>),
}

/// The environment declaration one recovery request carries, as the caller's parameters state it.
///
/// Parsing the declaration and binding the opened snapshot are two steps: this one reads no
/// artifact at all, so a parameter this adapter cannot read never becomes a read of anything.
pub(crate) struct Declaration {
    policy: EnvironmentPolicy,
    profile: RuntimeProfile,
    loader: LoaderId,
    boot: BootArchives,
}

impl Declaration {
    pub(crate) fn has_boot_archives(&self) -> bool {
        !matches!(self.boot, BootArchives::None)
    }

    /// This declaration bound to the physical view one invocation opened, opening any explicitly
    /// declared `--boot-jar` / `--boot-jmod` archives under `budget`.
    ///
    /// When no boot archives are declared, returns the unmodified base request and a single-
    /// snapshot `content` vector with zero extra reads. When boot archives are declared, validates
    /// the primary snapshot's kind against `SingleClass` / `PlainJar`, checks for reserved
    /// `"boot"` loader collision before reading boot inputs, verifies each boot archive is a
    /// `Zip` snapshot, and wraps the request via [`EnvironmentRequest::with_boot_domain`].
    pub(crate) fn bind_with_boot(
        &self,
        engine: &Engine,
        snapshot: &ArtifactSnapshot,
        scope: &PhysicalScope,
        budget: &mut Budget,
    ) -> Result<(EnvironmentRequest, Vec<ArtifactSnapshot>), Error> {
        let base = EnvironmentRequest {
            snapshot: snapshot.id().clone(),
            scope: scope.clone(),
            policy: self.policy.clone(),
            profile: self.profile.clone(),
            loader: self.loader.clone(),
        };
        let (paths, is_jmod) = match &self.boot {
            BootArchives::None => return Ok((base, vec![snapshot.clone()])),
            BootArchives::Jars(paths) => (paths.as_slice(), false),
            BootArchives::Jmods(paths) => (paths.as_slice(), true),
        };
        match &self.policy {
            EnvironmentPolicy::SingleClass if snapshot.kind() != ArtifactKind::StandaloneClass => {
                return Err(Error::invalid_input(
                    "environment_policy_snapshot_kind_mismatch",
                    format!(
                        "the `single_class` policy is declared over snapshot `{}`, whose kind is \
                         not a standalone class file",
                        snapshot.id().0
                    ),
                ));
            }
            EnvironmentPolicy::PlainJar if snapshot.kind() != ArtifactKind::Zip => {
                return Err(Error::invalid_input(
                    "environment_policy_snapshot_kind_mismatch",
                    format!(
                        "the `plain_jar` policy is declared over snapshot `{}`, whose kind is \
                         not a ZIP/JAR archive",
                        snapshot.id().0
                    ),
                ));
            }
            _ => {}
        }
        if self.loader.0 == BOOT_LOADER_ID {
            return Err(Error::invalid_input(
                "boot_domain_loader_collision",
                format!(
                    "request loader `{BOOT_LOADER_ID}` collides with the reserved boot parent \
                     loader"
                ),
            ));
        }
        let mut content = Vec::with_capacity(1 + paths.len());
        content.push(snapshot.clone());
        let mut boot_roots = Vec::with_capacity(paths.len());
        for path in paths {
            let boot_snapshot = engine.open(ArtifactInput::Path(path.clone()), budget)?;
            if boot_snapshot.kind() != ArtifactKind::Zip {
                return Err(Error::invalid_input(
                    "cli_boot_archive_not_zip",
                    format!(
                        "boot archive `{}` is not a ZIP/JAR/JMOD archive",
                        path.display()
                    ),
                ));
            }
            let root = if is_jmod {
                LoadRoot::jmod_classes(boot_snapshot.id().clone())
            } else {
                LoadRoot::jar_root(boot_snapshot.id().clone())
            };
            boot_roots.push(root);
            content.push(boot_snapshot);
        }
        let env = base.with_boot_domain(boot_roots)?;
        Ok((env, content))
    }
}

impl EnvironmentArgs {
    /// The declaration these parameters state.
    ///
    /// The adapter states what the caller stated — a policy, its roots, a profile and a loader — and
    /// hands the declaration to the library, which builds the environment and owns every check a
    /// policy has (a kind mismatch, a root the request did not provide). Nothing here reads a
    /// Manifest, activates a nested library or organizes a layout into roots.
    pub(crate) fn declaration(&self) -> Result<Declaration, Error> {
        let policy = match self.policy {
            Policy::SingleClass => EnvironmentPolicy::SingleClass,
            Policy::PlainJar => EnvironmentPolicy::PlainJar,
            Policy::ExplicitClasspath => EnvironmentPolicy::ExplicitClasspath {
                roots: self.load_roots()?,
            },
        };
        let profile = match &self.profile {
            Some(document) => parse_argument(document, "cli_profile_json", "the runtime profile")?,
            None => RuntimeProfile {
                java_release: self.release,
                multi_release: match self.multi_release {
                    MultiRelease::Disabled => MultiReleasePolicy::Disabled,
                    MultiRelease::Enabled => MultiReleasePolicy::Enabled,
                },
                layout: match self.layout {
                    Layout::Generic => LayoutMode::Generic,
                    Layout::War => LayoutMode::War,
                    Layout::SpringBoot => LayoutMode::SpringBoot,
                },
            },
        };
        let boot = match (!self.boot_jars.is_empty(), !self.boot_jmods.is_empty()) {
            (false, false) => BootArchives::None,
            (true, false) => BootArchives::Jars(self.boot_jars.clone()),
            (false, true) => BootArchives::Jmods(self.boot_jmods.clone()),
            (true, true) => {
                return Err(Error::invalid_input(
                    "cli_boot_conflict",
                    "`--boot-jar` and `--boot-jmod` cannot be combined",
                ));
            }
        };
        Ok(Declaration {
            policy,
            profile,
            loader: LoaderId(self.loader.clone()),
            boot,
        })
    }
}

/// The plane one source-tree manifest ran under.
///
/// A budget stop is distinguished from every other non-complete execution. The later document
/// charge cannot recover that fact from its own `Budget::check` error.
fn source_tree_plane(execution: &ExecutionReport) -> Plane {
    match execution {
        ExecutionReport::Partial {
            reason: TerminationReason::BudgetExceeded { .. },
            ..
        } => Plane::BudgetStop,
        other => plane_of(other),
    }
}

/// What one execution plane states.
fn plane_of(execution: &ExecutionReport) -> Plane {
    match execution {
        ExecutionReport::Complete { .. } => Plane::Complete,
        ExecutionReport::Partial { .. }
        | ExecutionReport::Cancelled { .. }
        | ExecutionReport::Failed { .. } => Plane::Incomplete,
    }
}

/// The plane one class view ran under: the report's own execution.
///
/// The library merges the search, the class read and every requested body's stop into that one
/// plane, so a view with a stopped body is already non-`Complete` there. The adapter reads it and
/// derives nothing: walking `bodies` here would be a second implementation of the library's merge,
/// and the two would be free to disagree.
fn class_view_plane(report: &ClassViewReport) -> Plane {
    plane_of(&report.execution)
}

fn method_disassembly_plane(report: &MethodDisassemblyReport) -> Plane {
    plane_of(&report.execution)
}

/// The plane one recovery presentation ran under.
fn method_recovery_plane(report: &MethodRecoveryReport) -> Plane {
    plane_of(&report.presentation.execution)
}

/// The plane one class-source presentation ran under: the report's own execution.
///
/// The library merges every member's run — its analysis plane and its recovery plane — into that one
/// plane, so a class one of whose members stopped is already non-`Complete` there. The adapter reads
/// it and derives nothing: walking `methods` here would be a second implementation of the library's
/// merge, and the two would be free to disagree.
fn class_source_plane(report: &ClassSourceReport) -> Plane {
    plane_of(&report.execution)
}

fn document<T: Serialize>(value: &T) -> Result<Value, Failure> {
    serde_json::to_value(value)
        .map_err(|error| Failure::delivery("cli_document_json", io::Error::other(error)))
}

fn document_bytes(value: &Value) -> Result<Vec<u8>, Failure> {
    let mut bytes = serde_json::to_vec(value)
        .map_err(|error| Failure::delivery("cli_document_json", io::Error::other(error)))?;
    bytes.push(b'\n');
    Ok(bytes)
}

/// The two standard streams one report's text mode writes.
///
/// Every line is a `path = value` rendering of one field of the very document the JSON mode writes,
/// so the correspondence between the renderings is a property of how this is written. The one
/// exception is a report that carries a text body: that field *is* the body, so it is written
/// verbatim to standard output and the whole document beside it becomes bookkeeping.
fn render_text(document: &Value, body: Option<&[&str]>) -> Rendering {
    let mut content = String::new();
    let mut bookkeeping = String::new();
    match body.and_then(|path| lookup_text(document, path)) {
        Some((path, text)) => {
            content.push_str(text);
            project(document, Some(path.as_str()), &mut |_, line| {
                bookkeeping.push_str(&line);
            });
        }
        None => project(document, None, &mut |is_bookkeeping, line| {
            if is_bookkeeping {
                bookkeeping.push_str(&line);
            } else {
                content.push_str(&line);
            }
        }),
    }
    Rendering::Text {
        content: content.into_bytes(),
        bookkeeping: bookkeeping.into_bytes(),
    }
}

/// Renders one JSON document as `path = value` lines, skipping one field path when asked to.
fn project(value: &Value, skip: Option<&str>, emit: &mut impl FnMut(bool, String)) {
    render_field(value, "", skip, emit);
}

fn render_field(
    value: &Value,
    path: &str,
    skip: Option<&str>,
    emit: &mut impl FnMut(bool, String),
) {
    match value {
        Value::Object(fields) => {
            for (key, child) in fields {
                let child_path = join(path, key);
                if skip != Some(child_path.as_str()) {
                    render_field(child, &child_path, skip, emit);
                }
            }
        }
        Value::Array(items) if !items.is_empty() && items.iter().all(Value::is_object) => {
            for (index, child) in items.iter().enumerate() {
                let child_path = format!("{path}.{index}");
                if skip != Some(child_path.as_str()) {
                    render_field(child, &child_path, skip, emit);
                }
            }
        }
        leaf => emit(bookkeeping(path), format!("{path} = {leaf}\n")),
    }
}

fn join(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_owned()
    } else {
        format!("{path}.{key}")
    }
}

/// Whether one field path belongs to a report's bookkeeping planes rather than to its content.
///
/// The five names are the vocabulary every entry point publishes its bookkeeping under: what a
/// request limited, what it consumed, what it looked at, how far it got, and what it observed. A
/// content field is not named one of them, so this is a path-segment test rather than a list of the
/// fields this adapter happens to know about — and a plane a later report adds under the same
/// vocabulary is separated without the adapter being told about it.
fn bookkeeping(path: &str) -> bool {
    const PLANES: [&str; 5] = ["limits", "usage", "coverage", "execution", "diagnostics"];
    path.split('.').any(|segment| PLANES.contains(&segment))
}

/// The text one report holds at `path`, when it holds a string there.
fn lookup_text<'a>(document: &'a Value, path: &[&str]) -> Option<(String, &'a str)> {
    let text = lookup(document, path)?.as_str()?;
    Some((path.join("."), text))
}

fn lookup<'a>(document: &'a Value, path: &[&str]) -> Option<&'a Value> {
    let mut current = document;
    for segment in path {
        current = current.as_object()?.get(*segment)?;
    }
    Some(current)
}

fn write_stream(stream: &mut impl Write, operation: &str, bytes: &[u8]) -> Result<(), Failure> {
    stream
        .write_all(bytes)
        .map_err(|error| Failure::delivery(operation, error))
}

/// Writes the document to the named file.
///
/// The file is created only after the document was serialized and funded: a refused `output_bytes`
/// charge never leaves a file behind, and the bytes written are the ones standard output would have
/// received.
fn write_file(path: &Path, bytes: &[u8]) -> Result<(), Failure> {
    let mut file =
        File::create(path).map_err(|error| Failure::delivery("cli_create_output", error))?;
    file.write_all(bytes)
        .map_err(|error| Failure::delivery("cli_write_output", error))
}

/// Creates the named report only when the path does not already exist.
///
/// `create_new` is the whole check: an existing path or another name for it is left untouched, and
/// a file this call created but could not finish is removed. The delivered tree is not.
fn write_new_output(path: &Path, bytes: &[u8]) -> Result<(), Failure> {
    let mut file =
        File::create_new(path).map_err(|error| Failure::delivery("cli_create_output", error))?;
    if let Err(error) = file.write_all(bytes).and_then(|()| file.flush()) {
        drop(file);
        let _ = std::fs::remove_file(path);
        return Err(Failure::delivery("cli_write_output", error));
    }
    Ok(())
}
