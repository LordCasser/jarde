//! The narrow fact port recovery consumes instead of opening artifacts or resolver scopes.
//!
//! D14.3: `RecoveryFactPort` extends the existing `RecoveryHeaders` supplier — the same
//! `caller_loader` and `Error: From<jarde_reader::error::Error>` bound, no second trait set —
//! with the environment identity and the three demands every recovery entry reads through. The
//! root package implements it once (`src/fact_port.rs`); signatures use the existing physical
//! and stop types and hand the suppliers' own responses over verbatim, without a wrapper shape.

use jarde_jvm::environment::ResolutionEnvironment;
use jarde_jvm::ir::AnalysisStage;
use jarde_jvm::method_ir::{MethodIr, MethodIrAnalysis};
use jarde_jvm::resolver::ReadReason;
use jarde_reader::budget::Budget;
use jarde_reader::model::PhysicalMethodId;
use jarde_reader::view::LoaderId;

pub use crate::generic_source_proof::{MemberUseScan, scan_member_uses};
pub use crate::source_proof::{DependencyResult, RecoveryHeaders, ReferenceClassHeader};

/// The request-bound fact supply D14.3 fixes for recovery: the environment every demand is issued
/// against, one header demand, one member-IR demand and one bounded member-use scan.
pub trait RecoveryFactPort: RecoveryHeaders {
    /// The one resolution environment all demands of this port are bound to.
    fn environment(&self) -> &ResolutionEnvironment;

    /// Demand the header resolving `owner` for `initiating_loader`, under the read reason that
    /// justifies the read. The engine's report is handed over verbatim: uncertainty, stops and
    /// diagnostics stay in `jarde_jvm::engine::HeaderDemandReport`, not a second shape.
    fn demand_header(
        &mut self,
        initiating_loader: &LoaderId,
        owner: &[u8],
        reason: ReadReason,
        budget: &mut Budget,
    ) -> std::result::Result<jarde_jvm::engine::HeaderDemandReport, Self::Error>;

    /// Demand one member's analysis by its exact physical identity, the requested stages and the
    /// read reason. The first demand runs; a repeat with the same exact parameters returns the
    /// kept full result; a budget stop is reported as a stop, never as a missing member.
    fn demand_member_ir(
        &mut self,
        defining_loader: &LoaderId,
        member: &PhysicalMethodId,
        stages: &[AnalysisStage],
        reason: ReadReason,
        budget: &mut Budget,
    ) -> std::result::Result<&MethodIrAnalysis, Self::Error>;

    /// One bounded member-use scan over `ir`. `None` keeps the existing scanner's meaning — a
    /// body without `Code` — never "no uses"; partial coverage stays visible as
    /// `MemberUseScan::complete == false`. The default is the exact existing scanner: the scan is
    /// a pure IR traversal whose only failure is the reader error, handed back verbatim.
    fn scan_member_uses(
        &mut self,
        ir: &MethodIr,
        capture_bootstrap: bool,
        capture_generic_call_values: bool,
        budget: &mut Budget,
    ) -> jarde_reader::error::Result<Option<MemberUseScan>> {
        scan_member_uses(ir, capture_bootstrap, capture_generic_call_values, budget)
    }

    /// Demand one member's IR and run one bounded member-use scan over it in a single port call.
    ///
    /// Returns `Ok(None)` when the member analysis did not finish as `Complete`, resolved to a
    /// different physical member, or has no `Code`. Request-ending stops (budget / cancellation)
    /// propagate as `Err`.
    #[allow(clippy::too_many_arguments)]
    fn demand_member_use_scan(
        &mut self,
        defining_loader: &LoaderId,
        member: &PhysicalMethodId,
        stages: &[AnalysisStage],
        reason: ReadReason,
        capture_bootstrap: bool,
        capture_generic_call_values: bool,
        budget: &mut Budget,
    ) -> std::result::Result<Option<MemberUseScan>, Self::Error> {
        let analyzed = self.demand_member_ir(defining_loader, member, stages, reason, budget)?;
        if !matches!(
            analyzed.report().execution,
            jarde_reader::model::ExecutionReport::Complete { .. }
        ) || &analyzed.report().method != member
        {
            return Ok(None);
        }
        Ok(scan_member_uses(
            analyzed.ir(),
            capture_bootstrap,
            capture_generic_call_values,
            budget,
        )?)
    }
}
