//! Read-only proof-obligation observations materialized on demand through
//! [`crate::evidence::RecoveryEvidenceKind::ProofObligations`] (JV-D).
//!
//! # Contract
//!
//! - Observations are derived strictly from the same run's already-decided rule plans and region
//!   fallback outcomes after the artifact text is committed. Selecting `ProofObligations` never
//!   re-runs analysis, never grants additional rewriting authority, and never alters the committed
//!   text, recovery outcome, or core diagnostics.
//! - Only obligations actually evaluated by this run are emitted:
//!   - [`ProofObligationOutcome::Proved`] records an obligation whose structural preconditions held;
//!   - [`ProofObligationOutcome::Unproved`] records a candidate declined because a bounded
//!     precondition or shape check failed. `Unproved` never claims the bytecode is unexpressible in
//!     Java — only that this run's proof did not admit it.
//!   - Absence of an observation for a BCI or rule means it was not observed (or was excluded by
//!     driver range / truncated by budget), never that a proof succeeded.
//! - Materialization obeys the existing D3 `EvidencePhase` budget and cancellation contract: each
//!   emitted record charges one `IrItems` unit before construction, and a tight budget or
//!   cancellation truncates cleanly to `EvidenceState::Partial { delivered }` or
//!   `EvidenceState::NotPerformed` while keeping the committed text intact.

use jarde_reader::model::PhysicalMethodId;
use serde::Serialize;

use crate::evidence::{BytecodeRange, RecoveryEvidenceKind};
use crate::pass::RuleVersion;

/// Outcome of one proof obligation actually evaluated during recovery.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProofObligationOutcome {
    /// Every structural precondition checked by the owning rule held.
    Proved,
    /// A bounded precondition or shape check failed and the candidate was conservatively declined.
    ///
    /// `Unproved` is strictly a statement about this run's proof, never a claim that the input is
    /// unexpressible in Java.
    Unproved,
}

/// One read-only proof-obligation observation from a single recovery run.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ProofObligationRecord {
    /// Physical method identity this observation belongs to, disambiguating identical BCIs across
    /// distinct methods, overloads, or class definitions.
    pub method: Option<PhysicalMethodId>,
    /// The recovery rule and version that evaluated this obligation.
    pub rule: RuleVersion,
    /// Primary driver BCI anchoring the obligation, or `None` for body-wide verdicts.
    pub bci: Option<u32>,
    /// All driver BCIs directly involved in this obligation (sorted, deduplicated).
    pub positions: Vec<u32>,
    /// Whether this run's proof admitted or conservatively declined the candidate.
    pub outcome: ProofObligationOutcome,
    /// Machine-readable refusal or reason code when `Unproved`, or `None` when `Proved`.
    pub code: Option<String>,
    /// Concise explanation of the proved shape or the unmet precondition.
    pub reason: String,
}

/// Internal unmaterialized observation staged only when `ProofObligations` is selected.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ProofObligationDraft {
    pub(crate) rule: RuleVersion,
    pub(crate) bci: Option<u32>,
    pub(crate) positions: Vec<u32>,
    pub(crate) outcome: ProofObligationOutcome,
    pub(crate) code: Option<&'static str>,
    pub(crate) reason: String,
}

impl ProofObligationDraft {
    pub(crate) fn proved(
        rule: RuleVersion,
        bci: Option<u32>,
        positions: Vec<u32>,
        reason: impl Into<String>,
    ) -> Self {
        Self {
            rule,
            bci,
            positions: normalize_positions(bci, positions),
            outcome: ProofObligationOutcome::Proved,
            code: None,
            reason: reason.into(),
        }
    }

    pub(crate) fn unproved(
        rule: RuleVersion,
        bci: Option<u32>,
        positions: Vec<u32>,
        code: &'static str,
        reason: impl Into<String>,
    ) -> Self {
        Self {
            rule,
            bci,
            positions: normalize_positions(bci, positions),
            outcome: ProofObligationOutcome::Unproved,
            code: Some(code),
            reason: reason.into(),
        }
    }

    /// Whether this observation is selected by `range`: body-wide obligations (empty `positions`)
    /// are selected whenever the category is requested; positioned obligations match when any of
    /// their driver BCIs lies inside `[range.start(), range.end())`.
    pub(crate) fn matches_range(&self, range: Option<BytecodeRange>) -> bool {
        self.positions.is_empty()
            || range.is_none_or(|range| range.intersects_any(self.positions.iter().copied()))
    }

    /// Deterministic sort key so observation order never depends on hash or iteration noise.
    pub(crate) fn sort_key(
        &self,
    ) -> (
        Option<u32>,
        &'static str,
        &'static str,
        ProofObligationOutcome,
        Option<&'static str>,
    ) {
        (
            self.bci,
            self.rule.rule(),
            self.rule.version(),
            self.outcome,
            self.code,
        )
    }

    /// Materializes the owning public record, recording construction against D1 demand counters.
    pub(crate) fn into_record(self, method: Option<&PhysicalMethodId>) -> ProofObligationRecord {
        crate::demand_counts::record_built(RecoveryEvidenceKind::ProofObligations);
        ProofObligationRecord {
            method: method.cloned(),
            rule: self.rule,
            bci: self.bci,
            positions: self.positions,
            outcome: self.outcome,
            code: self.code.map(str::to_owned),
            reason: self.reason,
        }
    }
}

fn normalize_positions(bci: Option<u32>, mut positions: Vec<u32>) -> Vec<u32> {
    if let Some(primary) = bci {
        positions.push(primary);
    }
    positions.sort_unstable();
    positions.dedup();
    positions
}
