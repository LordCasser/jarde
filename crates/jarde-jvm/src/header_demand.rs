//! Request-scoped class-header demands.
//!
//! One [`HeaderDemandScope`] borrows the content and environment of a single class task. It does
//! not clone the environment, and it owns the one closure every demand of that task shares:
//! [`HeaderDemandScope::demand_from_caller`]/[`HeaderDemandScope::demand_from_loader`] select a
//! class header, [`HeaderDemandScope::resolve_member`] resolves a member symbol inside the same
//! closure (taking the enclosing method per call, because a class task shares one scope across
//! methods), and [`HeaderDemandScope::analyze_member_ir`] runs one member's IR demand through it.
//! [`known_header_from`] is the read-only peek that can show a signature already known to be
//! absent; `None` is not a negative answer.

use crate::environment::{
    CallerContext, EnvironmentIdentity, EnvironmentProblem, ResolutionEnvironment,
    environment_diagnostics, require_content_snapshot, unavailable_diagnostic,
    validate_environment,
};
use crate::ir::{AnalysisStage, MemberIrDemand};
use crate::method_ir::{MethodIr, MethodIrAnalysis};
use crate::providers::{HeaderClosure, HeaderLookup, HeaderLookupState};
use crate::resolver::{
    ClosureResolutionEnv, ClosureResolutionQuery, HeaderRead, RESOLUTION_NOT_IMPLEMENTED,
    ReadReason, ReferenceUse, ResolutionReport, demand_for, read_reason,
    resolution_report_in_closure, symbol_kind, terminal,
};
use jarde_reader::artifact::{ArtifactSnapshot, EntryReadMode};
use jarde_reader::budget::{Budget, BudgetDimension};
use jarde_reader::classfile::ClassFacts;
use jarde_reader::error::{Error, Result};
use jarde_reader::model::{
    Diagnostic, ExecutionReport, PhysicalDefinitionId, PhysicalMethodId, SymbolRef,
    TerminationReason,
};
use jarde_reader::prepared::PreparedClass;
use jarde_reader::view::LoaderId;
use std::sync::Arc;

/// The class one ordered search selected.
#[derive(Clone, Debug)]
pub struct SelectedHeader {
    pub definition: PhysicalDefinitionId,
    pub defining_loader: LoaderId,
    pub facts: Arc<ClassFacts>,
    bytes: Option<Arc<[u8]>>,
}

impl SelectedHeader {
    /// Raw bytes retained only when this scope parsed the winning class.
    ///
    /// A facts hint ([`HeaderDemandScope::with_known_header`], [`HeaderDemandScope::with_method_ir`],
    /// [`HeaderDemandScope::with_prepared_class`]) leaves this `None`. The caller that already
    /// holds a [`PreparedClass`] borrows [`PreparedClass::bytes`] when `definition` is that class.
    pub fn bytes(&self) -> Option<&[u8]> {
        self.bytes.as_deref()
    }
}

/// Why a demand produced no header selection.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ResolutionGap {
    EnvironmentRejected,
    BudgetExceeded {
        dimension: BudgetDimension,
    },
    Cancelled,
    /// Reader, listing, or damaged-candidate code, unchanged.
    Failed {
        code: String,
    },
}

/// What one header demand decided.
#[derive(Clone, Debug)]
pub enum HeaderDemandOutcome {
    Found(SelectedHeader),
    /// `uncertain` is false only when the search examined every declared position and found
    /// nothing. That is the negative. Anything short of that search is not a `Missing`.
    Missing {
        uncertain: bool,
    },
    Ambiguous {
        candidates: Vec<PhysicalDefinitionId>,
    },
    Unknown {
        gap: ResolutionGap,
    },
}

/// One header demand, including an environment rejection or a typed stop.
///
/// Stops are `Ok` reports. `Err` is not used for cancellation, budget, damage, or a rejected
/// environment.
pub struct HeaderDemandReport {
    pub outcome: HeaderDemandOutcome,
    /// [`crate::resolver::terminal`] for a search stop; `Failed { Unsupported {
    /// resolution_not_implemented } }` when the environment was rejected.
    pub execution: ExecutionReport,
    pub diagnostics: Vec<Diagnostic>,
    /// Built once in [`HeaderDemandScope::open`] and shared by every report of that scope.
    pub environment_identity: Arc<EnvironmentIdentity>,
    /// Built once in [`HeaderDemandScope::open`] and shared by every report of that scope.
    /// Empty when the environment was accepted.
    pub environment_problems: Arc<[EnvironmentProblem]>,
}

/// Borrows one request's content and environment and reuses [`HeaderClosure`] for selection.
pub struct HeaderDemandScope<'a> {
    content: &'a [ArtifactSnapshot],
    environment: &'a ResolutionEnvironment,
    /// Checked at [`Self::open`] and retained. Header selection does not read it; a later member
    /// demand takes its own enclosing method because one class task shares this scope.
    #[allow(dead_code)]
    enclosing: Option<&'a PhysicalMethodId>,
    closure: HeaderClosure<'a>,
    identity: Arc<EnvironmentIdentity>,
    problems: Arc<[EnvironmentProblem]>,
    reads: Vec<HeaderRead>,
    /// Searches this scope actually started. A memo hit does not increment it; a clean miss does,
    /// because that miss is re-elected. Test-only: it is not part of the public report.
    #[cfg(test)]
    elections: u64,
}

impl<'a> HeaderDemandScope<'a> {
    /// Shape errors only: the runtime snapshot, and the enclosing method's owner snapshot when
    /// one is given, must be among `content`. Environment problems do not reject `open`.
    pub fn open(
        content: &'a [ArtifactSnapshot],
        environment: &'a ResolutionEnvironment,
        enclosing: Option<&'a PhysicalMethodId>,
    ) -> Result<Self> {
        Self::open_with_read_mode(content, environment, enclosing, EntryReadMode::Direct)
    }

    /// Opens a request-scoped class-header demand closure with an explicit root-entry
    /// [`EntryReadMode`].
    pub fn open_with_read_mode(
        content: &'a [ArtifactSnapshot],
        environment: &'a ResolutionEnvironment,
        enclosing: Option<&'a PhysicalMethodId>,
        read_mode: EntryReadMode,
    ) -> Result<Self> {
        require_content_snapshot(content, &environment.runtime.physical.snapshot)?;
        if let Some(enclosing) = enclosing {
            require_content_snapshot(content, enclosing.owner.snapshot())?;
        }
        let (problems, identity) = validate_environment(content, environment);
        Ok(Self {
            content,
            environment,
            enclosing,
            closure: HeaderClosure::new(content, environment)
                .with_read_mode(read_mode)
                .for_header_scope(),
            identity: Arc::new(identity),
            problems: Arc::from(problems),
            reads: Vec::new(),
            #[cfg(test)]
            elections: 0,
        })
    }

    /// The caller domain's loader. Not a defining loader.
    pub fn caller_loader(&self) -> &LoaderId {
        self.closure.caller_loader()
    }

    /// Physical hint. The ordered search still chooses the defining loader. A loader that is not
    /// a declared domain is not trusted: the facts are not installed.
    pub fn with_known_header(
        mut self,
        loader: &LoaderId,
        definition: &'a PhysicalDefinitionId,
        facts: &'a Arc<ClassFacts>,
    ) -> Self {
        if self
            .environment
            .domains
            .iter()
            .any(|domain| &domain.loader == loader)
        {
            self.closure.set_physical_hint(definition, facts, None);
        }
        self
    }

    /// Reuses [`MethodIr::class_read`] when the IR has one. Bytes stay absent.
    ///
    /// `class_read` is `Some` only when the run kept both the declaration and its facts bundle.
    /// That bundle is a strict header read, or a prepared class whose member table was required
    /// complete before the run published it. An incomplete prepared prefix never reaches here.
    pub fn with_method_ir(mut self, ir: &'a MethodIr) -> Self {
        if let Some((definition, facts)) = ir.class_read() {
            self.closure.set_physical_hint(definition, facts, None);
        }
        self
    }

    /// Verified prepared facts. A definition that is not this prepared class is `Err`.
    ///
    /// Does not copy [`PreparedClass::bytes`]. [`SelectedHeader::bytes`] stays absent; the caller
    /// borrows the prepared bytes when the selected definition is this one.
    pub fn with_prepared_class(
        mut self,
        prepared: &'a PreparedClass<'_>,
        definition: &'a PhysicalDefinitionId,
    ) -> Result<Self> {
        crate::providers::require_prepared_definition(prepared, definition)?;
        if let Err(error) = crate::providers::require_prepared_member_table(prepared) {
            let Error::InvalidInput { code, message } = error else {
                return Err(error);
            };
            self.closure.reject_incomplete_header(
                definition,
                &prepared.class_facts().this_class.raw().0,
                code,
                message,
            );
            return Ok(self);
        }
        self.closure
            .set_physical_hint(definition, prepared.facts_handle(), None);
        Ok(self)
    }

    pub fn demand_from_caller(
        &mut self,
        internal_name: &[u8],
        reason: ReadReason,
        budget: &mut Budget,
    ) -> Result<HeaderDemandReport> {
        let loader = self.caller_loader().clone();
        self.demand(&loader, internal_name, reason, budget)
    }

    pub fn demand_from_loader(
        &mut self,
        initiating_loader: &LoaderId,
        internal_name: &[u8],
        reason: ReadReason,
        budget: &mut Budget,
    ) -> Result<HeaderDemandReport> {
        self.demand(initiating_loader, internal_name, reason, budget)
    }

    /// Resolves one member symbol inside this scope's closure, under the caller's loader and the
    /// enclosing method of this call.
    ///
    /// The shape checks are the ones of the request entry this scope can fail: the reference use
    /// must name the symbol's kind, and an enclosing method's owner snapshot must be among the
    /// content the scope was opened with. The runtime snapshot was checked at
    /// [`HeaderDemandScope::open`], and neither it nor the environment changes afterwards, so
    /// these are the whole of [`crate::resolver::validate_request`]'s scope here. An invalid
    /// shape is an `Err`, never a `Missing` the member rules did not decide. Everything else is
    /// the shared mapping of [`resolution_report_in_closure`]: the report publishes this call's
    /// own reads, coverage, diagnostics and first stop, and the second item is the physical
    /// binding support the call consumed — the selected declaration's class, the ancestors it
    /// walked and the enclosing class the access rules read, with memo hits included and never
    /// counted as reads.
    pub fn resolve_member(
        &mut self,
        enclosing: Option<&PhysicalMethodId>,
        symbol: &SymbolRef,
        use_kind: ReferenceUse,
        budget: &mut Budget,
    ) -> Result<(ResolutionReport, Vec<HeaderRead>)> {
        if !use_kind.matches_symbol(symbol) {
            return Err(Error::invalid_input(
                "resolution_target_use_mismatch",
                format!(
                    "`{:?}` cannot reference a `{}` symbol; the target and the reference use \
                     kind must describe the same member kind",
                    use_kind,
                    symbol_kind(symbol)
                ),
            ));
        }
        if let Some(enclosing) = enclosing {
            require_content_snapshot(self.content, enclosing.owner.snapshot())?;
        }
        let caller = CallerContext {
            loader: self.caller_loader().clone(),
            enclosing: enclosing.cloned(),
        };
        self.closure.begin_support();
        let report = resolution_report_in_closure(
            ClosureResolutionEnv {
                content: self.content,
                environment: self.environment,
                problems: &self.problems,
                environment_identity: &self.identity,
            },
            ClosureResolutionQuery {
                target: symbol,
                use_kind,
                caller: &caller,
                dispatch: None,
            },
            &mut self.closure,
            budget,
        );
        let support = self
            .closure
            .take_support()
            .into_iter()
            .map(|read| HeaderRead {
                loader: read.loader,
                definition: read.definition,
                reason: read_reason(read.demand),
            })
            .collect();
        self.append_new_reads();
        Ok((report, support))
    }

    /// Analyzes one member's IR inside this scope's closure, under the caller's environment.
    ///
    /// `prepared` wins when the caller already prepared the member's class; otherwise a header
    /// this scope parsed and kept — with the bytes it was read from — is the driver's evidence;
    /// otherwise the driver reads the class itself through the closure. The run's reads enter
    /// this scope's confirmed reads after the call, whether the run completed or stopped in its
    /// report.
    pub fn analyze_member_ir(
        &mut self,
        defining_loader: &LoaderId,
        member: &PhysicalMethodId,
        stages: &[AnalysisStage],
        reason: ReadReason,
        prepared: Option<&PreparedClass<'_>>,
        budget: &mut Budget,
    ) -> Result<MethodIrAnalysis> {
        let retained_facts;
        let retained_bytes;
        let source = match prepared {
            Some(prepared) => crate::engine::DriverInput::Prepared(prepared),
            None => match self.closure.retained_header(&member.owner) {
                Some((facts, bytes)) => {
                    retained_facts = facts;
                    retained_bytes = bytes;
                    crate::engine::DriverInput::KnownHeader {
                        facts: &retained_facts,
                        bytes: &retained_bytes,
                    }
                }
                None => crate::engine::DriverInput::Content,
            },
        };
        let demand = MemberIrDemand {
            method: member,
            stages,
            defining_loader,
            reason,
        };
        let analysis = crate::engine::analyze_member_ir_in_scope(
            &mut self.closure,
            &demand,
            &self.problems,
            &self.identity,
            source,
            budget,
        );
        self.append_new_reads();
        analysis
    }

    /// Headers this scope newly read. A hint, a clean miss, and a memo hit add nothing.
    pub fn confirmed_reads(&self) -> &[HeaderRead] {
        &self.reads
    }

    /// Memo peek. Does not poll, charge, search, or decide.
    ///
    /// `Some` only when this initiating loader's search already selected that raw name. A clean
    /// miss, an ambiguous position, and a typed stop are `None`, which is not a negative. Two
    /// loaders are not collapsed by raw name.
    pub fn known_header_from(
        &self,
        initiating_loader: &LoaderId,
        internal_name: &[u8],
    ) -> Option<SelectedHeader> {
        let resolution = self.closure.decided(initiating_loader, internal_name)?;
        if resolution.lookup.state != HeaderLookupState::Found {
            return None;
        }
        self.selected(&resolution.lookup)
    }

    fn demand(
        &mut self,
        initiating_loader: &LoaderId,
        internal_name: &[u8],
        reason: ReadReason,
        budget: &mut Budget,
    ) -> Result<HeaderDemandReport> {
        if !self.problems.is_empty() {
            return Ok(self.rejected(budget));
        }
        let answer =
            self.closure
                .demand(initiating_loader, internal_name, demand_for(reason), budget);
        #[cfg(test)]
        if answer.searched {
            self.elections += 1;
        }
        self.append_new_reads();
        match answer.decision {
            Ok(handle) => {
                let lookup = self.closure.resolution(handle).lookup.clone();
                Ok(self.decided_report(&lookup, answer.examined, answer.positions, budget.usage()))
            }
            Err(error) => {
                let (execution, diagnostic) = terminal(&error, budget.usage());
                Ok(HeaderDemandReport {
                    outcome: HeaderDemandOutcome::Unknown {
                        gap: gap_of(&error),
                    },
                    execution,
                    diagnostics: vec![diagnostic],
                    environment_identity: Arc::clone(&self.identity),
                    environment_problems: Arc::clone(&self.problems),
                })
            }
        }
    }

    fn rejected(&self, budget: &Budget) -> HeaderDemandReport {
        let mut diagnostics = environment_diagnostics(&self.problems);
        diagnostics.push(unavailable_diagnostic(
            RESOLUTION_NOT_IMPLEMENTED,
            "demand-bound symbol resolution",
        ));
        HeaderDemandReport {
            outcome: HeaderDemandOutcome::Unknown {
                gap: ResolutionGap::EnvironmentRejected,
            },
            execution: ExecutionReport::Failed {
                reason: TerminationReason::Unsupported {
                    code: RESOLUTION_NOT_IMPLEMENTED.to_string(),
                },
                usage: budget.usage(),
            },
            diagnostics,
            environment_identity: Arc::clone(&self.identity),
            environment_problems: Arc::clone(&self.problems),
        }
    }

    /// Appends only the reads this scope has not published yet. A memo hit adds nothing.
    fn append_new_reads(&mut self) {
        let published = self.reads.len();
        for read in self.closure.reads().iter().skip(published) {
            self.reads.push(HeaderRead {
                loader: read.loader.clone(),
                definition: read.definition.clone(),
                reason: read_reason(read.demand),
            });
        }
    }

    fn decided_report(
        &self,
        lookup: &HeaderLookup,
        examined: u32,
        positions: u32,
        usage: jarde_reader::budget::UsageSnapshot,
    ) -> HeaderDemandReport {
        let outcome = match lookup.state {
            HeaderLookupState::Found => HeaderDemandOutcome::Found(
                self.selected(lookup)
                    .expect("a found lookup has a location and header"),
            ),
            HeaderLookupState::Missing => HeaderDemandOutcome::Missing {
                uncertain: examined != positions,
            },
            HeaderLookupState::Ambiguous => HeaderDemandOutcome::Ambiguous {
                candidates: lookup
                    .candidates
                    .iter()
                    .map(|location| location.definition.clone())
                    .collect(),
            },
        };
        HeaderDemandReport {
            outcome,
            execution: ExecutionReport::Complete { usage },
            diagnostics: Vec::new(),
            environment_identity: Arc::clone(&self.identity),
            environment_problems: Arc::clone(&self.problems),
        }
    }

    fn selected(&self, lookup: &HeaderLookup) -> Option<SelectedHeader> {
        let location = lookup.location.as_ref()?;
        let facts = Arc::clone(&lookup.header.as_ref()?.facts);
        Some(SelectedHeader {
            definition: location.definition.clone(),
            defining_loader: location.loader.clone(),
            facts,
            bytes: self.closure.retained_byte_arc(&location.definition),
        })
    }
}

fn gap_of(error: &Error) -> ResolutionGap {
    match error {
        Error::Cancelled { .. } => ResolutionGap::Cancelled,
        Error::BudgetExceeded { dimension, .. } => ResolutionGap::BudgetExceeded {
            dimension: *dimension,
        },
        Error::InvalidInput { code, .. }
        | Error::Io {
            operation: code, ..
        } => ResolutionGap::Failed { code: code.clone() },
        Error::Unsupported { code, .. } => ResolutionGap::Failed { code: code.clone() },
    }
}

#[cfg(test)]
mod tests {
    use super::{
        HeaderDemandOutcome, HeaderDemandScope, ResolutionGap, SelectedHeader, validate_environment,
    };
    use crate::ir::{AnalysisStage, MethodAnalysisRequest};
    use crate::resolver::{ReadReason, ReferenceUse, ResolutionRequest, ResolutionState};
    use jarde_reader::artifact::{ArtifactInput, ArtifactSnapshot};
    use jarde_reader::budget::{Budget, CancellationToken, Limits};
    use jarde_reader::classfile::class_facts;
    use jarde_reader::model::{
        ArchiveNameBytes, ClassBytesId, ContainerId, ContainerOrigin, Digest, ExecutionReport,
        JvmBytes, PhysicalClassLocation, PhysicalDefinitionId, PhysicalMethodId, PhysicalVariant,
        SnapshotId, SymbolRef, TerminationReason,
    };
    use jarde_reader::prepared::PreparedClass;
    use jarde_reader::view::{
        DelegationPolicy, LayoutMode, LoadDomain, LoadRoot, LoaderId, ModuleMode,
        MultiReleasePolicy, PhysicalScope, PhysicalView, RuntimeProfile, RuntimeUncertainty,
        RuntimeView,
    };
    use rawzip::{CompressionMethod, ZipArchiveWriter, path::EntryPath};
    use std::io::{Cursor, Write};
    use std::sync::Arc;

    fn limits() -> Limits {
        Limits {
            input_bytes: 1 << 20,
            archive_entries: 1_000,
            entry_bytes: 1 << 20,
            read_bytes: 1 << 20,
            class_bytes: 1 << 20,
            attribute_bytes: 1 << 20,
            code_bytes: 1 << 20,
            result_items: 1 << 20,
            output_bytes: 1 << 20,
            class_headers: 32,
            method_bodies: 8,
            ir_items: 1 << 20,
            ir_edges: 1 << 20,
            analysis_steps: 1 << 20,
            normalization_clones: 1 << 20,
            nested_depth: 8,
            dependency_depth: 4,
            elapsed_millis: u64::MAX,
        }
    }

    fn class_with(this_class: &[u8], super_class: Option<&[u8]>, major: u16) -> Vec<u8> {
        let mut names: Vec<&[u8]> = vec![this_class];
        names.extend(super_class);
        let mut pool = Vec::new();
        for (index, name) in names.iter().enumerate() {
            pool.push(1_u8);
            pool.extend_from_slice(&u16::try_from(name.len()).expect("name fits").to_be_bytes());
            pool.extend_from_slice(name);
            pool.push(7_u8);
            pool.extend_from_slice(
                &u16::try_from(1 + index * 2)
                    .expect("index fits")
                    .to_be_bytes(),
            );
        }
        let count = u16::try_from(names.len() * 2 + 1).expect("count fits");
        let mut bytes = 0xcafebabe_u32.to_be_bytes().to_vec();
        bytes.extend_from_slice(&0_u16.to_be_bytes());
        bytes.extend_from_slice(&major.to_be_bytes());
        bytes.extend_from_slice(&count.to_be_bytes());
        bytes.extend_from_slice(&pool);
        bytes.extend_from_slice(&0x0021_u16.to_be_bytes());
        bytes.extend_from_slice(&2_u16.to_be_bytes());
        bytes.extend_from_slice(&if super_class.is_some() { 4_u16 } else { 0_u16 }.to_be_bytes());
        bytes.extend_from_slice(&0_u16.to_be_bytes());
        bytes.extend_from_slice(&0_u16.to_be_bytes());
        bytes.extend_from_slice(&0_u16.to_be_bytes());
        bytes.extend_from_slice(&0_u16.to_be_bytes());
        bytes
    }

    /// A constant-pool writer for the member fixture: UTF-8 and Class entries only, with the
    /// indices the class file below names.
    struct Pool {
        bytes: Vec<u8>,
        next: u16,
    }

    impl Pool {
        fn new() -> Self {
            Self {
                bytes: Vec::new(),
                next: 1,
            }
        }

        fn utf8(&mut self, value: &[u8]) -> u16 {
            self.bytes.push(1);
            self.bytes.extend_from_slice(
                &u16::try_from(value.len())
                    .expect("fixture name fits")
                    .to_be_bytes(),
            );
            self.bytes.extend_from_slice(value);
            let index = self.next;
            self.next += 1;
            index
        }

        fn class(&mut self, name: u16) -> u16 {
            self.bytes.push(7);
            self.bytes.extend_from_slice(&name.to_be_bytes());
            let index = self.next;
            self.next += 1;
            index
        }
    }

    /// One class file with the fields and methods a member-resolution fixture declares.
    ///
    /// A method carries a one-byte `return` body; a field carries no attribute. Every name and
    /// descriptor is interned once, so the reader's member table sees exactly what the fixture
    /// states.
    fn class_with_members(
        this_class: &[u8],
        super_class: Option<&[u8]>,
        fields: &[(u16, &[u8], &[u8])],
        methods: &[(u16, &[u8], &[u8])],
    ) -> Vec<u8> {
        let mut pool = Pool::new();
        let this_name = pool.utf8(this_class);
        let this_index = pool.class(this_name);
        let super_index = super_class.map(|name| {
            let index = pool.utf8(name);
            pool.class(index)
        });
        let code = pool.utf8(b"Code");
        let fields: Vec<(u16, u16, u16)> = fields
            .iter()
            .map(|&(access, name, descriptor)| (access, pool.utf8(name), pool.utf8(descriptor)))
            .collect();
        let methods: Vec<(u16, u16, u16)> = methods
            .iter()
            .map(|&(access, name, descriptor)| (access, pool.utf8(name), pool.utf8(descriptor)))
            .collect();
        let mut bytes = 0xcafebabe_u32.to_be_bytes().to_vec();
        bytes.extend_from_slice(&0_u16.to_be_bytes());
        bytes.extend_from_slice(&52_u16.to_be_bytes());
        bytes.extend_from_slice(&pool.next.to_be_bytes());
        bytes.extend_from_slice(&pool.bytes);
        bytes.extend_from_slice(&0x0021_u16.to_be_bytes());
        bytes.extend_from_slice(&this_index.to_be_bytes());
        bytes.extend_from_slice(&super_index.unwrap_or(0).to_be_bytes());
        bytes.extend_from_slice(&0_u16.to_be_bytes());
        bytes.extend_from_slice(
            &u16::try_from(fields.len())
                .expect("fields fit")
                .to_be_bytes(),
        );
        for &(access, name, descriptor) in &fields {
            bytes.extend_from_slice(&access.to_be_bytes());
            bytes.extend_from_slice(&name.to_be_bytes());
            bytes.extend_from_slice(&descriptor.to_be_bytes());
            bytes.extend_from_slice(&0_u16.to_be_bytes());
        }
        bytes.extend_from_slice(
            &u16::try_from(methods.len())
                .expect("methods fit")
                .to_be_bytes(),
        );
        for &(access, name, descriptor) in &methods {
            bytes.extend_from_slice(&access.to_be_bytes());
            bytes.extend_from_slice(&name.to_be_bytes());
            bytes.extend_from_slice(&descriptor.to_be_bytes());
            bytes.extend_from_slice(&1_u16.to_be_bytes());
            let content = [1_u16, 1_u16]
                .into_iter()
                .flat_map(u16::to_be_bytes)
                .chain(1_u32.to_be_bytes())
                .chain([0xb1])
                .chain([0_u16, 0_u16].into_iter().flat_map(u16::to_be_bytes))
                .collect::<Vec<u8>>();
            bytes.extend_from_slice(&code.to_be_bytes());
            bytes.extend_from_slice(
                &u32::try_from(content.len())
                    .expect("fixture code fits")
                    .to_be_bytes(),
            );
            bytes.extend_from_slice(&content);
        }
        bytes.extend_from_slice(&0_u16.to_be_bytes());
        bytes
    }

    /// The definition one ZIP entry of the fixture snapshot holds.
    fn archive_definition(
        snapshot: &ArtifactSnapshot,
        entry_name: &[u8],
        bytes: &[u8],
        budget: &mut Budget,
    ) -> PhysicalDefinitionId {
        let origin = ContainerOrigin {
            snapshot: snapshot.id().clone(),
            root_container: ContainerId("root".into()),
            steps: Vec::new(),
        };
        let entries = snapshot
            .container_candidates(&origin, entry_name, budget)
            .expect("the fixture entry is listed");
        assert_eq!(entries.len(), 1, "one entry per class name");
        PhysicalDefinitionId {
            location: PhysicalClassLocation::ArchiveEntry {
                entry: entries[0].id.clone(),
            },
            class_bytes: ClassBytesId {
                digest: Digest(blake3::hash(bytes).to_hex().to_string()),
                length: bytes.len() as u64,
            },
            variant: PhysicalVariant::Base,
        }
    }

    fn zip(entries: &[(&[u8], &[u8])]) -> Vec<u8> {
        let mut output = Cursor::new(Vec::new());
        {
            let mut archive = ZipArchiveWriter::new(&mut output);
            for (name, data) in entries {
                let (mut entry, config) = archive
                    .new_file(EntryPath::verbatim(name.to_vec()))
                    .compression_method(CompressionMethod::new(0))
                    .start()
                    .unwrap();
                let mut writer = config.wrap(&mut entry);
                writer.write_all(data).unwrap();
                let (_, descriptor) = writer.finish().unwrap();
                entry.finish(descriptor).unwrap();
            }
            archive.finish().unwrap();
        }
        output.into_inner()
    }

    fn open(bytes: Vec<u8>) -> ArtifactSnapshot {
        ArtifactSnapshot::open(ArtifactInput::bytes(bytes), &mut Budget::new(limits()))
            .expect("fixture opens")
    }

    fn container(snapshot: &ArtifactSnapshot) -> LoadRoot {
        LoadRoot::Container {
            origin: ContainerOrigin {
                snapshot: snapshot.id().clone(),
                root_container: ContainerId("root".into()),
                steps: Vec::new(),
            },
            prefix: ArchiveNameBytes(Vec::new()),
        }
    }

    fn standalone(snapshot: &ArtifactSnapshot) -> LoadRoot {
        LoadRoot::StandaloneClass {
            snapshot: snapshot.id().clone(),
        }
    }

    fn domain(
        loader: &str,
        parent: Option<&str>,
        delegation: DelegationPolicy,
        roots: Vec<LoadRoot>,
    ) -> LoadDomain {
        LoadDomain {
            loader: LoaderId(loader.to_string()),
            parent_loader: parent.map(|parent| LoaderId(parent.to_string())),
            delegation,
            roots,
            module_mode: ModuleMode::ClassPath,
            external_override: RuntimeUncertainty::None,
            runtime_transformation: RuntimeUncertainty::None,
        }
    }

    fn environment(
        snapshot: &ArtifactSnapshot,
        caller: LoadDomain,
        domains: Vec<LoadDomain>,
    ) -> crate::environment::ResolutionEnvironment {
        crate::environment::ResolutionEnvironment {
            runtime: RuntimeView {
                physical: PhysicalView {
                    snapshot: snapshot.id().clone(),
                    scope: PhysicalScope::SnapshotAll,
                },
                profile: RuntimeProfile {
                    java_release: 8,
                    multi_release: MultiReleasePolicy::Disabled,
                    layout: LayoutMode::Generic,
                },
                load_domain: caller,
            },
            domains,
            providers: Vec::new(),
        }
    }

    fn definition(snapshot: &ArtifactSnapshot, bytes: &[u8]) -> PhysicalDefinitionId {
        PhysicalDefinitionId {
            location: PhysicalClassLocation::StandaloneRoot {
                snapshot: snapshot.id().clone(),
            },
            class_bytes: ClassBytesId {
                digest: Digest(blake3::hash(bytes).to_hex().to_string()),
                length: bytes.len() as u64,
            },
            variant: PhysicalVariant::Base,
        }
    }

    fn found(report: &super::HeaderDemandReport) -> &SelectedHeader {
        match &report.outcome {
            HeaderDemandOutcome::Found(header) => header,
            other => panic!("expected a selected header, got {other:?}"),
        }
    }

    /// One class hierarchy for the member tests: `p/Child -> p/Mid -> p/Base`, with the
    /// package-private field and the public static method both declared on `p/Base`, and a
    /// `p/Caller` class whose `run()V` is the enclosing method.
    struct MemberFixture {
        snapshot: ArtifactSnapshot,
        environment: crate::environment::ResolutionEnvironment,
        base: PhysicalDefinitionId,
        mid: PhysicalDefinitionId,
        child: PhysicalDefinitionId,
        caller: PhysicalDefinitionId,
        enclosing: PhysicalMethodId,
    }

    impl MemberFixture {
        fn new() -> Self {
            let base = class_with_members(
                b"p/Base",
                Some(b"java/lang/Object"),
                &[(0x0000, b"f", b"I")],
                &[(0x0009, b"m", b"()V")],
            );
            let mid = class_with_members(b"p/Mid", Some(b"p/Base"), &[], &[]);
            let child = class_with_members(b"p/Child", Some(b"p/Mid"), &[], &[]);
            let caller = class_with_members(
                b"p/Caller",
                Some(b"java/lang/Object"),
                &[],
                &[(0x0001, b"run", b"()V")],
            );
            let snapshot = open(zip(&[
                (b"p/Base.class", &base),
                (b"p/Mid.class", &mid),
                (b"p/Child.class", &child),
                (b"p/Caller.class", &caller),
            ]));
            let mut budget = Budget::new(limits());
            let base = archive_definition(&snapshot, b"p/Base.class", &base, &mut budget);
            let mid = archive_definition(&snapshot, b"p/Mid.class", &mid, &mut budget);
            let child = archive_definition(&snapshot, b"p/Child.class", &child, &mut budget);
            let caller = archive_definition(&snapshot, b"p/Caller.class", &caller, &mut budget);
            let domain = domain(
                "app",
                None,
                DelegationPolicy::ParentFirst,
                vec![container(&snapshot)],
            );
            let environment = environment(&snapshot, domain.clone(), vec![domain]);
            let enclosing = PhysicalMethodId {
                owner: caller.clone(),
                name: JvmBytes(b"run".to_vec()),
                descriptor: JvmBytes(b"()V".to_vec()),
            };
            Self {
                snapshot,
                environment,
                base,
                mid,
                child,
                caller,
                enclosing,
            }
        }

        fn field(&self) -> SymbolRef {
            SymbolRef::Field {
                owner: JvmBytes(b"p/Child".to_vec()),
                name: JvmBytes(b"f".to_vec()),
                descriptor: JvmBytes(b"I".to_vec()),
            }
        }

        fn method(&self) -> SymbolRef {
            SymbolRef::Method {
                owner: JvmBytes(b"p/Child".to_vec()),
                name: JvmBytes(b"m".to_vec()),
                descriptor: JvmBytes(b"()V".to_vec()),
            }
        }

        /// The bindings the field call consults, in consultation order: the owner, the two
        /// ancestors above it, and the enclosing class the package-private access rule reads.
        fn field_support(&self) -> Vec<(PhysicalDefinitionId, ReadReason)> {
            vec![
                (self.child.clone(), ReadReason::MemberOwner),
                (self.mid.clone(), ReadReason::ParentChain),
                (self.base.clone(), ReadReason::ParentChain),
                (self.caller.clone(), ReadReason::MemberOwner),
            ]
        }

        /// The bindings the public static method call consults: the owner and the two ancestors
        /// above it; the public access rule reads no caller class.
        fn method_support(&self) -> Vec<(PhysicalDefinitionId, ReadReason)> {
            vec![
                (self.child.clone(), ReadReason::MemberOwner),
                (self.mid.clone(), ReadReason::ParentChain),
                (self.base.clone(), ReadReason::ParentChain),
            ]
        }
    }

    #[test]
    fn found_reread_without_cache_is_one_parse_and_the_same_arc() {
        let bytes = class_with(b"p/A", Some(b"java/lang/Object"), 52);
        let snapshot = open(zip(&[(b"p/A.class", &bytes)]));
        let caller = domain(
            "app",
            None,
            DelegationPolicy::ParentFirst,
            vec![container(&snapshot)],
        );
        let env = environment(&snapshot, caller.clone(), vec![caller]);
        let mut scope =
            HeaderDemandScope::open(std::slice::from_ref(&snapshot), &env, None).unwrap();
        assert!(scope.closure.caller_loader().0 == "app");
        let mut budget = Budget::new(limits());
        let first = scope
            .demand_from_caller(b"p/A", ReadReason::RequestedDefinition, &mut budget)
            .unwrap();
        let again = scope
            .demand_from_caller(b"p/A", ReadReason::ParentChain, &mut budget)
            .unwrap();
        assert!(Arc::ptr_eq(
            &first.environment_identity,
            &again.environment_identity
        ));
        assert!(Arc::ptr_eq(
            &first.environment_problems,
            &again.environment_problems
        ));
        let first = found(&first);
        let again = found(&again);
        assert_eq!(budget.usage().class_headers, 1);
        assert!(Arc::ptr_eq(&first.facts, &again.facts));
        assert_eq!(first.bytes(), Some(bytes.as_slice()));
        assert_eq!(again.bytes(), Some(bytes.as_slice()));
        assert_eq!(scope.confirmed_reads().len(), 1);
        assert_eq!(
            scope.confirmed_reads()[0].reason,
            ReadReason::RequestedDefinition
        );
        assert_eq!(scope.elections, 1);
        let peeked = scope
            .known_header_from(&LoaderId("app".into()), b"p/A")
            .expect("the selected header is peekable");
        assert!(Arc::ptr_eq(&peeked.facts, &first.facts));
        assert!(
            scope
                .known_header_from(&LoaderId("other".into()), b"p/A")
                .is_none(),
            "a different initiating loader is not the same key"
        );
    }

    #[test]
    fn child_loader_selects_the_parent_definition_and_keeps_same_names_apart() {
        let parent_base = class_with(b"p/Base", None, 52);
        let child_base = class_with(b"p/Base", None, 51);
        let child_class = class_with(b"p/Child", Some(b"p/Base"), 52);
        let parent = open(zip(&[
            (b"p/Child.class", &child_class),
            (b"p/Base.class", &parent_base),
        ]));
        let child = open(zip(&[(b"p/Base.class", &child_base)]));
        let parent_domain = domain(
            "parent",
            None,
            DelegationPolicy::ParentFirst,
            vec![container(&parent)],
        );
        let child_domain = domain(
            "child",
            Some("parent"),
            DelegationPolicy::ChildFirst,
            vec![container(&child)],
        );
        let env = environment(
            &child,
            child_domain.clone(),
            vec![child_domain, parent_domain],
        );
        let content = [parent, child];
        let mut scope = HeaderDemandScope::open(&content, &env, None).unwrap();
        let mut budget = Budget::new(limits());
        let selected = scope
            .demand_from_caller(b"p/Child", ReadReason::RequestedDefinition, &mut budget)
            .unwrap();
        let selected = found(&selected);
        assert_eq!(selected.defining_loader, LoaderId("parent".into()));
        assert_eq!(selected.bytes(), Some(child_class.as_slice()));
        let parent_loader = selected.defining_loader.clone();
        let base = scope
            .demand_from_loader(
                &parent_loader,
                b"p/Base",
                ReadReason::ParentChain,
                &mut budget,
            )
            .unwrap();
        let base = found(&base);
        assert_eq!(base.defining_loader, LoaderId("parent".into()));
        assert_eq!(base.facts.major_version, 52);
        assert_eq!(base.bytes(), Some(parent_base.as_slice()));
        let child_copy = scope
            .demand_from_loader(
                &LoaderId("child".into()),
                b"p/Base",
                ReadReason::RequestedDefinition,
                &mut budget,
            )
            .unwrap();
        let child_copy = found(&child_copy);
        assert_eq!(child_copy.defining_loader, LoaderId("child".into()));
        assert_eq!(child_copy.facts.major_version, 51);
        assert_ne!(child_copy.definition, base.definition);
        assert_eq!(scope.confirmed_reads().len(), 3);
        assert_eq!(budget.usage().class_headers, 3);
        assert!(
            scope
                .known_header_from(&LoaderId("child".into()), b"p/Base")
                .unwrap()
                .facts
                .major_version
                == 51
        );
        assert!(
            scope
                .known_header_from(&LoaderId("parent".into()), b"p/Base")
                .unwrap()
                .facts
                .major_version
                == 52
        );
    }

    #[test]
    fn clean_missing_records_nothing_and_is_re_elected() {
        let snapshot = open(zip(&[]));
        let caller = domain(
            "app",
            None,
            DelegationPolicy::ParentFirst,
            vec![container(&snapshot)],
        );
        let env = environment(&snapshot, caller.clone(), vec![caller]);
        let mut scope =
            HeaderDemandScope::open(std::slice::from_ref(&snapshot), &env, None).unwrap();
        let mut budget = Budget::new(limits());
        for _ in 0..2 {
            let report = scope
                .demand_from_caller(b"p/Missing", ReadReason::RequestedDefinition, &mut budget)
                .unwrap();
            assert!(matches!(
                report.outcome,
                HeaderDemandOutcome::Missing { uncertain: false }
            ));
        }
        assert!(scope.confirmed_reads().is_empty());
        assert_eq!(budget.usage().class_headers, 0);
        assert_eq!(scope.elections, 2, "a clean miss is not a memo hit");
        assert!(
            scope
                .known_header_from(scope.caller_loader(), b"p/Missing")
                .is_none()
        );
    }

    #[test]
    fn a_standalone_miss_keeps_the_unrelated_header_and_re_elects() {
        let other = class_with(b"other/O", None, 52);
        let standalone_snapshot = open(other.clone());
        let empty = open(zip(&[]));
        let caller = domain(
            "app",
            None,
            DelegationPolicy::ParentFirst,
            vec![standalone(&standalone_snapshot), container(&empty)],
        );
        let env = environment(&empty, caller.clone(), vec![caller]);
        let content = [standalone_snapshot, empty];
        let mut scope = HeaderDemandScope::open(&content, &env, None).unwrap();
        let mut budget = Budget::new(limits());
        let first = scope
            .demand_from_caller(b"p/Missing", ReadReason::RequestedDefinition, &mut budget)
            .unwrap();
        assert!(matches!(
            first.outcome,
            HeaderDemandOutcome::Missing { uncertain: false }
        ));
        assert_eq!(budget.usage().class_headers, 1);
        assert_eq!(scope.confirmed_reads().len(), 1);
        let read_bytes = budget.usage().read_bytes;
        let second = scope
            .demand_from_caller(b"p/Missing", ReadReason::RequestedDefinition, &mut budget)
            .unwrap();
        assert!(matches!(
            second.outcome,
            HeaderDemandOutcome::Missing { uncertain: false }
        ));
        assert_eq!(budget.usage().class_headers, 1);
        assert_eq!(budget.usage().read_bytes, read_bytes);
        assert_eq!(scope.confirmed_reads().len(), 1);
        assert_eq!(scope.elections, 2);
        assert!(
            scope
                .known_header_from(&LoaderId("app".into()), b"p/Missing")
                .is_none()
        );
    }

    #[test]
    fn a_cancelled_hot_hit_polls_and_keeps_the_decision() {
        let bytes = class_with(b"p/A", None, 52);
        let snapshot = open(zip(&[(b"p/A.class", &bytes)]));
        let caller = domain(
            "app",
            None,
            DelegationPolicy::ParentFirst,
            vec![container(&snapshot)],
        );
        let env = environment(&snapshot, caller.clone(), vec![caller]);
        let mut scope =
            HeaderDemandScope::open(std::slice::from_ref(&snapshot), &env, None).unwrap();
        let token = CancellationToken::new();
        let mut budget = Budget::with_cancellation_token(limits(), token.clone());
        let selected = scope
            .demand_from_caller(b"p/A", ReadReason::RequestedDefinition, &mut budget)
            .unwrap();
        let facts = Arc::clone(&found(&selected).facts);
        token.cancel();
        let stopped = scope
            .demand_from_caller(b"p/A", ReadReason::RequestedDefinition, &mut budget)
            .unwrap();
        assert!(matches!(
            stopped.outcome,
            HeaderDemandOutcome::Unknown {
                gap: ResolutionGap::Cancelled
            }
        ));
        assert!(matches!(
            stopped.execution,
            ExecutionReport::Cancelled { .. }
        ));
        assert_eq!(budget.usage().class_headers, 1);
        assert_eq!(scope.elections, 1);
        assert_eq!(scope.confirmed_reads().len(), 1);
        let peeked = scope
            .known_header_from(&LoaderId("app".into()), b"p/A")
            .unwrap();
        assert!(Arc::ptr_eq(&peeked.facts, &facts));
    }

    #[test]
    fn environment_rejection_and_a_damaged_candidate_are_typed_stops() {
        let bytes = class_with(b"p/A", None, 52);
        let snapshot = open(zip(&[(b"p/A.class", &bytes)]));
        let mut caller = domain(
            "app",
            None,
            DelegationPolicy::ParentFirst,
            vec![container(&snapshot)],
        );
        caller.module_mode = ModuleMode::ModulePath;
        let env = environment(&snapshot, caller.clone(), vec![caller.clone(), caller]);
        let (problems, identity) = validate_environment(std::slice::from_ref(&snapshot), &env);
        assert!(problems.len() >= 2);
        let mut scope =
            HeaderDemandScope::open(std::slice::from_ref(&snapshot), &env, None).unwrap();
        let mut budget = Budget::new(limits());
        let rejected = scope
            .demand_from_caller(b"p/A", ReadReason::RequestedDefinition, &mut budget)
            .unwrap();
        assert!(matches!(
            rejected.outcome,
            HeaderDemandOutcome::Unknown {
                gap: ResolutionGap::EnvironmentRejected
            }
        ));
        assert!(matches!(
            rejected.execution,
            ExecutionReport::Failed {
                reason: TerminationReason::Unsupported { ref code },
                ..
            } if code == "resolution_not_implemented"
        ));
        assert_eq!(rejected.environment_problems.as_ref(), problems.as_slice());
        assert_eq!(rejected.environment_identity.as_ref(), &identity);
        let again = scope
            .demand_from_caller(b"p/A", ReadReason::RequestedDefinition, &mut budget)
            .unwrap();
        assert!(Arc::ptr_eq(
            &rejected.environment_identity,
            &again.environment_identity
        ));
        assert!(Arc::ptr_eq(
            &rejected.environment_problems,
            &again.environment_problems
        ));
        assert_eq!(
            scope.elections, 0,
            "a rejected environment starts no search"
        );
        assert_eq!(rejected.diagnostics.len(), problems.len() + 1);
        assert!(
            rejected
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "resolution_not_implemented")
        );
        assert_eq!(budget.usage().class_headers, 0);
        assert!(scope.confirmed_reads().is_empty());

        let damaged = open(zip(&[(b"p/Bad.class", b"not-a-class")]));
        let caller = domain(
            "app",
            None,
            DelegationPolicy::ParentFirst,
            vec![container(&damaged)],
        );
        let env = environment(&damaged, caller.clone(), vec![caller]);
        let mut scope =
            HeaderDemandScope::open(std::slice::from_ref(&damaged), &env, None).unwrap();
        let mut budget = Budget::new(limits());
        let first = scope
            .demand_from_caller(b"p/Bad", ReadReason::RequestedDefinition, &mut budget)
            .unwrap();
        let HeaderDemandOutcome::Unknown {
            gap: ResolutionGap::Failed { code },
        } = &first.outcome
        else {
            panic!("damaged candidate is a typed failure: {:?}", first.outcome);
        };
        assert!(matches!(
            &first.execution,
            ExecutionReport::Failed { reason: TerminationReason::Error { code: execution_code }, .. }
                if execution_code == code
        ));
        assert_eq!(first.diagnostics[0].code, *code);
        assert!(scope.confirmed_reads().is_empty());
        let charged = budget.usage().class_headers;
        assert!(charged >= 1);
        let second = scope
            .demand_from_caller(b"p/Bad", ReadReason::RequestedDefinition, &mut budget)
            .unwrap();
        assert!(matches!(
            second.outcome,
            HeaderDemandOutcome::Unknown { .. }
        ));
        assert!(
            budget.usage().class_headers > charged,
            "a stop is not memoized"
        );
        assert_eq!(scope.elections, 2);
    }

    #[test]
    fn hints_do_not_override_search_order_or_invent_bytes() {
        let bytes = class_with(b"p/A", None, 52);
        let snapshot = open(bytes.clone());
        let id = definition(&snapshot, &bytes);
        let mut parsed = Budget::new(limits());
        let facts = Arc::new(class_facts(&bytes, &mut parsed).unwrap());
        let caller = domain(
            "app",
            None,
            DelegationPolicy::ParentFirst,
            vec![standalone(&snapshot)],
        );
        let env = environment(&snapshot, caller.clone(), vec![caller]);
        let mut scope = HeaderDemandScope::open(std::slice::from_ref(&snapshot), &env, None)
            .unwrap()
            .with_known_header(&LoaderId("no-such".into()), &id, &facts);
        let mut budget = Budget::new(limits());
        let unknown = scope
            .demand_from_loader(
                &LoaderId("no-such".into()),
                b"p/A",
                ReadReason::RequestedDefinition,
                &mut budget,
            )
            .unwrap();
        assert!(matches!(
            unknown.outcome,
            HeaderDemandOutcome::Unknown {
                gap: ResolutionGap::Failed { .. }
            }
        ));
        assert_eq!(budget.usage().class_headers, 0);
        let mut scope = HeaderDemandScope::open(std::slice::from_ref(&snapshot), &env, None)
            .unwrap()
            .with_known_header(&LoaderId("app".into()), &id, &facts);
        let mut budget = Budget::new(limits());
        let selected = scope
            .demand_from_caller(b"p/A", ReadReason::RequestedDefinition, &mut budget)
            .unwrap();
        let selected = found(&selected);
        assert!(Arc::ptr_eq(&selected.facts, &facts));
        assert!(selected.bytes().is_none());
        assert_eq!(budget.usage().class_headers, 0);
        assert!(scope.confirmed_reads().is_empty());

        let read = crate::providers::read_definition_class(
            std::slice::from_ref(&snapshot),
            &id,
            &mut Budget::new(limits()),
        )
        .unwrap();
        let prepared = PreparedClass::prepare(&read, &mut Budget::new(limits())).unwrap();
        let mut scope = HeaderDemandScope::open(std::slice::from_ref(&snapshot), &env, None)
            .unwrap()
            .with_prepared_class(&prepared, &id)
            .unwrap();
        let mut budget = Budget::new(limits());
        let selected = scope
            .demand_from_caller(b"p/A", ReadReason::RequestedDefinition, &mut budget)
            .unwrap();
        let selected = found(&selected);
        assert_eq!(&selected.definition, &id);
        assert!(
            selected.bytes().is_none(),
            "prepared bytes stay with the caller"
        );
        assert_eq!(prepared.bytes(), bytes.as_slice());
        assert!(Arc::ptr_eq(&selected.facts, prepared.facts_handle()));
        assert_eq!(budget.usage().class_headers, 0);
    }

    #[test]
    fn method_ir_hint_reuses_facts_without_bytes_and_open_checks_shape() {
        let bytes = jarde_reader::classfile::test_class::single_method(52, 1, 0, &[0xb1]);
        let snapshot = open(bytes.clone());
        let id = definition(&snapshot, &bytes);
        let caller = domain(
            "app",
            None,
            DelegationPolicy::ParentFirst,
            vec![standalone(&snapshot)],
        );
        let env = environment(&snapshot, caller.clone(), vec![caller]);
        let request = MethodAnalysisRequest {
            environment: env.clone(),
            method: PhysicalMethodId {
                owner: id.clone(),
                name: JvmBytes(b"method".to_vec()),
                descriptor: JvmBytes(b"()V".to_vec()),
            },
            stages: vec![AnalysisStage::RawFacts],
        };
        let analysis = crate::engine::analyze_method_ir(
            std::slice::from_ref(&snapshot),
            &request,
            &mut Budget::new(limits()),
        )
        .unwrap();
        let mut scope = HeaderDemandScope::open(std::slice::from_ref(&snapshot), &env, None)
            .unwrap()
            .with_method_ir(analysis.ir());
        let mut budget = Budget::new(limits());
        let selected = scope
            .demand_from_caller(b"Test", ReadReason::RequestedDefinition, &mut budget)
            .unwrap();
        let selected = found(&selected);
        assert!(selected.bytes().is_none());
        assert_eq!(budget.usage().class_headers, 0);
        let (ir_definition, ir_facts) = analysis.ir().class_read().unwrap();
        assert_eq!(&selected.definition, ir_definition);
        assert!(Arc::ptr_eq(&selected.facts, ir_facts));

        let foreign = PhysicalMethodId {
            owner: PhysicalDefinitionId {
                location: PhysicalClassLocation::StandaloneRoot {
                    snapshot: SnapshotId("missing".into()),
                },
                class_bytes: id.class_bytes.clone(),
                variant: PhysicalVariant::Base,
            },
            name: JvmBytes(b"m".to_vec()),
            descriptor: JvmBytes(b"()V".to_vec()),
        };
        match HeaderDemandScope::open(std::slice::from_ref(&snapshot), &env, Some(&foreign)) {
            Err(jarde_reader::error::Error::InvalidInput { code, .. }) => {
                assert_eq!(code, "resolution_snapshot_mismatch");
            }
            Ok(_) => panic!("a foreign enclosing snapshot is a shape error"),
            Err(error) => panic!("unexpected shape error: {error}"),
        }
        let _ = ResolutionRequest {
            environment: env,
            target: SymbolRef::Class {
                owner: JvmBytes(b"Test".to_vec()),
            },
            use_kind: ReferenceUse::ClassReference,
            caller: crate::environment::CallerContext {
                loader: LoaderId("app".into()),
                enclosing: None,
            },
            dispatch: None,
        };
    }

    #[test]
    fn an_incomplete_prepared_member_table_is_not_a_complete_header() {
        let mut bytes = class_with(b"p/A", Some(b"java/lang/Object"), 52);
        let methods_at = bytes.len() - 4;
        bytes[methods_at + 1] = 1;
        let snapshot = open(bytes.clone());
        let id = definition(&snapshot, &bytes);
        let read = crate::providers::read_definition_class(
            std::slice::from_ref(&snapshot),
            &id,
            &mut Budget::new(limits()),
        )
        .unwrap();
        let prepared = PreparedClass::prepare(&read, &mut Budget::new(limits())).unwrap();
        let stop = prepared
            .member_table_stop()
            .expect("the declared method record was never read")
            .clone();
        let caller = domain(
            "app",
            None,
            DelegationPolicy::ParentFirst,
            vec![standalone(&snapshot)],
        );
        let env = environment(&snapshot, caller.clone(), vec![caller]);
        let mut scope = HeaderDemandScope::open(std::slice::from_ref(&snapshot), &env, None)
            .unwrap()
            .with_prepared_class(&prepared, &id)
            .unwrap();
        let mut budget = Budget::new(limits());
        let stopped = scope
            .demand_from_caller(b"p/A", ReadReason::RequestedDefinition, &mut budget)
            .unwrap();
        let HeaderDemandOutcome::Unknown {
            gap: ResolutionGap::Failed { code },
        } = &stopped.outcome
        else {
            panic!(
                "incomplete prepared facts are not a header: {:?}",
                stopped.outcome
            );
        };
        assert_eq!(code, &stop.code);
        assert!(matches!(
            &stopped.execution,
            ExecutionReport::Failed {
                reason: TerminationReason::Error { code: execution_code },
                ..
            } if execution_code == code
        ));
        assert_eq!(budget.usage().class_headers, 0);
        assert!(scope.confirmed_reads().is_empty());
        assert!(
            scope
                .known_header_from(&LoaderId("app".into()), b"p/A")
                .is_none()
        );
        let again = scope
            .demand_from_caller(b"p/A", ReadReason::RequestedDefinition, &mut budget)
            .unwrap();
        assert!(matches!(
            again.outcome,
            HeaderDemandOutcome::Unknown {
                gap: ResolutionGap::Failed { .. }
            }
        ));
        assert_eq!(
            budget.usage().class_headers,
            0,
            "the local stop is not a new read"
        );
        assert_eq!(scope.elections, 2, "a typed stop is not memoized");
    }

    #[test]
    fn a_field_member_call_reuses_the_closure_and_support_across_two_calls() {
        let fixture = MemberFixture::new();
        let mut budget = Budget::new(limits());
        let mut scope = HeaderDemandScope::open(
            std::slice::from_ref(&fixture.snapshot),
            &fixture.environment,
            Some(&fixture.enclosing),
        )
        .unwrap();
        let symbol = fixture.field();
        let (first, first_support) = scope
            .resolve_member(
                Some(&fixture.enclosing),
                &symbol,
                ReferenceUse::FieldRead,
                &mut budget,
            )
            .unwrap();
        assert_eq!(first.state, Some(ResolutionState::Resolved));
        let resolved = first.resolved.as_ref().expect("the field resolved");
        assert_eq!(resolved.loader, LoaderId("app".into()));
        assert_eq!(resolved.definition, fixture.base);
        assert_eq!(
            resolved.member,
            SymbolRef::Field {
                owner: JvmBytes(b"p/Base".to_vec()),
                name: JvmBytes(b"f".to_vec()),
                descriptor: JvmBytes(b"I".to_vec()),
            }
        );
        let expected = fixture.field_support();
        assert_eq!(first.reads.len(), expected.len());
        for (read, (definition, reason)) in first.reads.iter().zip(&expected) {
            assert_eq!(read.loader, LoaderId("app".into()));
            assert_eq!(read.definition, *definition);
            assert_eq!(read.reason, *reason);
        }
        let support: Vec<(PhysicalDefinitionId, ReadReason)> = first_support
            .iter()
            .map(|read| (read.definition.clone(), read.reason))
            .collect();
        assert_eq!(support, expected);
        assert_eq!(scope.confirmed_reads().len(), expected.len());
        assert_eq!(budget.usage().class_headers, 4);

        let (second, second_support) = scope
            .resolve_member(
                Some(&fixture.enclosing),
                &symbol,
                ReferenceUse::FieldRead,
                &mut budget,
            )
            .unwrap();
        assert_eq!(second.state, Some(ResolutionState::Resolved));
        assert_eq!(second.resolved, first.resolved);
        assert!(second.reads.is_empty(), "a memo-hit call reads nothing");
        assert_eq!(second_support, first_support);
        assert_eq!(scope.confirmed_reads().len(), expected.len());
        assert_eq!(budget.usage().class_headers, 4, "no second read");
        assert_eq!(first.environment_identity, second.environment_identity);
        assert_eq!(first.environment_problems, second.environment_problems);
    }

    #[test]
    fn a_method_member_call_reuses_the_closure_and_support_across_two_calls() {
        let fixture = MemberFixture::new();
        let mut budget = Budget::new(limits());
        let mut scope = HeaderDemandScope::open(
            std::slice::from_ref(&fixture.snapshot),
            &fixture.environment,
            Some(&fixture.enclosing),
        )
        .unwrap();
        let symbol = fixture.method();
        let (first, first_support) = scope
            .resolve_member(
                Some(&fixture.enclosing),
                &symbol,
                ReferenceUse::InvokeStatic,
                &mut budget,
            )
            .unwrap();
        assert_eq!(first.state, Some(ResolutionState::Resolved));
        let resolved = first.resolved.as_ref().expect("the method resolved");
        assert_eq!(resolved.loader, LoaderId("app".into()));
        assert_eq!(resolved.definition, fixture.base);
        assert_eq!(
            resolved.member,
            SymbolRef::Method {
                owner: JvmBytes(b"p/Base".to_vec()),
                name: JvmBytes(b"m".to_vec()),
                descriptor: JvmBytes(b"()V".to_vec()),
            }
        );
        let expected = fixture.method_support();
        assert_eq!(first.reads.len(), expected.len());
        let support: Vec<(PhysicalDefinitionId, ReadReason)> = first_support
            .iter()
            .map(|read| (read.definition.clone(), read.reason))
            .collect();
        assert_eq!(support, expected);
        assert_eq!(budget.usage().class_headers, 3);

        let (second, second_support) = scope
            .resolve_member(
                Some(&fixture.enclosing),
                &symbol,
                ReferenceUse::InvokeStatic,
                &mut budget,
            )
            .unwrap();
        assert_eq!(second.state, Some(ResolutionState::Resolved));
        assert_eq!(second.resolved, first.resolved);
        assert!(second.reads.is_empty(), "a memo-hit call reads nothing");
        assert_eq!(second_support, first_support);
        assert_eq!(budget.usage().class_headers, 3, "no second read");
    }

    #[test]
    fn a_cancelled_hot_member_hit_stops_before_serving_support() {
        let fixture = MemberFixture::new();
        let token = CancellationToken::new();
        let mut budget = Budget::with_cancellation_token(limits(), token.clone());
        let mut scope = HeaderDemandScope::open(
            std::slice::from_ref(&fixture.snapshot),
            &fixture.environment,
            Some(&fixture.enclosing),
        )
        .unwrap();
        let symbol = fixture.field();
        let (first, first_support) = scope
            .resolve_member(
                Some(&fixture.enclosing),
                &symbol,
                ReferenceUse::FieldRead,
                &mut budget,
            )
            .unwrap();
        assert_eq!(first.state, Some(ResolutionState::Resolved));
        let reads = first.reads.len();
        assert_eq!(reads, first_support.len());
        token.cancel();
        let (stopped, stopped_support) = scope
            .resolve_member(
                Some(&fixture.enclosing),
                &symbol,
                ReferenceUse::FieldRead,
                &mut budget,
            )
            .unwrap();
        assert_eq!(stopped.state, None);
        assert!(matches!(
            stopped.execution,
            ExecutionReport::Cancelled { .. }
        ));
        assert!(stopped.reads.is_empty());
        assert!(
            stopped_support.is_empty(),
            "a hit the poll refused is not support"
        );
        assert_eq!(stopped.diagnostics[0].code, "cancelled");
        assert_eq!(scope.confirmed_reads().len(), reads);
        assert_eq!(budget.usage().class_headers, 4, "no second read");
    }

    #[test]
    fn resolve_member_reports_invalid_shapes_as_errors() {
        let fixture = MemberFixture::new();
        let mut budget = Budget::new(limits());
        let mut scope = HeaderDemandScope::open(
            std::slice::from_ref(&fixture.snapshot),
            &fixture.environment,
            Some(&fixture.enclosing),
        )
        .unwrap();
        let class_symbol = SymbolRef::Class {
            owner: JvmBytes(b"p/Child".to_vec()),
        };
        match scope.resolve_member(
            Some(&fixture.enclosing),
            &class_symbol,
            ReferenceUse::FieldRead,
            &mut budget,
        ) {
            Err(jarde_reader::error::Error::InvalidInput { code, .. }) => {
                assert_eq!(code, "resolution_target_use_mismatch");
            }
            other => panic!("a use-kind mismatch is a shape error, got {other:?}"),
        }
        match scope.resolve_member(
            Some(&fixture.enclosing),
            &fixture.method(),
            ReferenceUse::FieldRead,
            &mut budget,
        ) {
            Err(jarde_reader::error::Error::InvalidInput { code, .. }) => {
                assert_eq!(code, "resolution_target_use_mismatch");
            }
            other => panic!("a method named by a field read is a shape error, got {other:?}"),
        }
        let foreign = PhysicalMethodId {
            owner: PhysicalDefinitionId {
                location: PhysicalClassLocation::StandaloneRoot {
                    snapshot: SnapshotId("missing".into()),
                },
                class_bytes: fixture.caller.class_bytes.clone(),
                variant: PhysicalVariant::Base,
            },
            name: JvmBytes(b"run".to_vec()),
            descriptor: JvmBytes(b"()V".to_vec()),
        };
        match scope.resolve_member(
            Some(&foreign),
            &fixture.field(),
            ReferenceUse::FieldRead,
            &mut budget,
        ) {
            Err(jarde_reader::error::Error::InvalidInput { code, .. }) => {
                assert_eq!(code, "resolution_snapshot_mismatch");
            }
            other => panic!("a foreign enclosing snapshot is a shape error, got {other:?}"),
        }
        assert!(scope.confirmed_reads().is_empty());
        assert_eq!(budget.usage().class_headers, 0);
    }

    #[test]
    fn a_prepared_enclosing_hint_binds_without_materializing_and_support_stays_consistent() {
        let fixture = MemberFixture::new();
        let read = crate::providers::read_definition_class(
            std::slice::from_ref(&fixture.snapshot),
            &fixture.caller,
            &mut Budget::new(limits()),
        )
        .unwrap();
        let prepared = PreparedClass::prepare(&read, &mut Budget::new(limits())).unwrap();
        let mut budget = Budget::new(limits());
        let mut scope = HeaderDemandScope::open(
            std::slice::from_ref(&fixture.snapshot),
            &fixture.environment,
            Some(&fixture.enclosing),
        )
        .unwrap()
        .with_prepared_class(&prepared, &fixture.caller)
        .unwrap();
        let symbol = fixture.field();
        let (first, first_support) = scope
            .resolve_member(
                Some(&fixture.enclosing),
                &symbol,
                ReferenceUse::FieldRead,
                &mut budget,
            )
            .unwrap();
        assert_eq!(first.state, Some(ResolutionState::Resolved));
        assert_eq!(
            first.resolved.as_ref().map(|resolved| &resolved.definition),
            Some(&fixture.base)
        );
        let expected = fixture.field_support();
        assert_eq!(first.reads.len(), 3);
        for read in &first.reads {
            assert_ne!(
                read.definition, fixture.caller,
                "the exact hint is not materialized a second time"
            );
        }
        let support: Vec<(PhysicalDefinitionId, ReadReason)> = first_support
            .iter()
            .map(|read| (read.definition.clone(), read.reason))
            .collect();
        assert_eq!(support, expected);
        assert_eq!(budget.usage().class_headers, 3);
        assert_eq!(scope.confirmed_reads().len(), 3);
        let (second, second_support) = scope
            .resolve_member(
                Some(&fixture.enclosing),
                &symbol,
                ReferenceUse::FieldRead,
                &mut budget,
            )
            .unwrap();
        assert!(second.reads.is_empty());
        assert_eq!(second_support, first_support);
        assert_eq!(budget.usage().class_headers, 3);
        assert_eq!(scope.confirmed_reads().len(), 3);
    }

    #[test]
    fn analyze_member_ir_reuses_a_prepared_class_without_a_second_header_read() {
        let fixture = MemberFixture::new();
        let read = crate::providers::read_definition_class(
            std::slice::from_ref(&fixture.snapshot),
            &fixture.caller,
            &mut Budget::new(limits()),
        )
        .unwrap();
        let prepared = PreparedClass::prepare(&read, &mut Budget::new(limits())).unwrap();
        let mut budget = Budget::new(limits());
        let mut scope = HeaderDemandScope::open(
            std::slice::from_ref(&fixture.snapshot),
            &fixture.environment,
            Some(&fixture.enclosing),
        )
        .unwrap()
        .with_prepared_class(&prepared, &fixture.caller)
        .unwrap();
        let (first, _) = scope
            .resolve_member(
                Some(&fixture.enclosing),
                &fixture.field(),
                ReferenceUse::FieldRead,
                &mut budget,
            )
            .unwrap();
        assert_eq!(first.state, Some(ResolutionState::Resolved));
        assert_eq!(scope.confirmed_reads().len(), 3);
        let headers = budget.usage().class_headers;
        assert_eq!(headers, 3);
        let member = PhysicalMethodId {
            owner: fixture.caller.clone(),
            name: JvmBytes(b"run".to_vec()),
            descriptor: JvmBytes(b"()V".to_vec()),
        };
        let analysis = scope
            .analyze_member_ir(
                &LoaderId("app".into()),
                &member,
                &[AnalysisStage::RawFacts],
                ReadReason::DriverMethodBody,
                Some(&prepared),
                &mut budget,
            )
            .unwrap();
        assert!(matches!(
            analysis.report().execution,
            ExecutionReport::Complete { .. }
        ));
        let declaration = analysis
            .ir()
            .declaration()
            .expect("the driver member's declaration is published");
        assert_eq!(declaration.name().0.as_slice(), b"run");
        assert_eq!(
            scope.confirmed_reads().len(),
            4,
            "the prepared read is published once, as evidence of the read that prepared it"
        );
        assert_eq!(
            budget.usage().class_headers,
            headers,
            "the prepared class is not read a second time"
        );
        assert_eq!(budget.usage().method_bodies, 1);
        let again = scope
            .analyze_member_ir(
                &LoaderId("app".into()),
                &member,
                &[AnalysisStage::RawFacts],
                ReadReason::DriverMethodBody,
                Some(&prepared),
                &mut budget,
            )
            .unwrap();
        assert!(matches!(
            again.report().execution,
            ExecutionReport::Complete { .. }
        ));
        assert_eq!(scope.confirmed_reads().len(), 4);
        assert_eq!(budget.usage().class_headers, headers);
    }
}
