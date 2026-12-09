//! Class-unit source map bound to a published UTF-8 class source text via BLAKE3 digest.
//!
//! Every range in [`ClassSourceMap`] is a half-open UTF-8 byte interval `[start, end)` recorded
//! directly from the single-pass class emitter's write cursor (or relocated through exact edit
//! offsets in [`crate::class_unit::plan::ClassModificationPlan`]) — never back-projected by
//! substring search over the final string.

use std::ops::Range;

use jarde_reader::artifact::budget_dimension_code;
use jarde_reader::budget::{Budget, CountedBudgetDimension};
use jarde_reader::error::Error as ReaderError;
use jarde_reader::model::PhysicalMethodId;
use serde::Serialize;

use crate::source_map::{
    MemberFamilyDerivedKind, MemberFamilyDerivedProjection, MemberFamilyPhysicalAnchor,
};

/// Explicit publication state of a class-level [`ClassSourceMap`].
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ClassSourceMapState {
    /// `RecoveryEvidenceKind::SourceMap` was not requested; `records()` carries only essential
    /// derived projection spans (if any) and no optional metadata/gap materialization ran.
    #[default]
    NotRequested,
    /// Optional class-level mapping completed over the published class text.
    Complete,
    /// Optional class-level mapping stopped early (budget/cancellation) or covers a unit with
    /// truncated member/method-map evidence; `records()` and `metadata()` hold the valid bound
    /// prefix and `gaps()` explains every omission.
    Partial {
        reason: String,
        omitted_records: u64,
    },
}

/// Which metadata-derived declaration construct a [`ClassSourceMetadataOrigin`] anchors.
///
/// Metadata origins never fabricate a bytecode index (`bci`); they point directly to the class,
/// field, or method metadata anchor that produced the declaration bytes.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClassSourceMetadataKind {
    ClassHeader,
    FieldDeclaration,
    MethodDeclaration,
}

/// One metadata-backed byte range in the published class source text.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ClassSourceMetadataOrigin {
    pub kind: ClassSourceMetadataKind,
    pub start: usize,
    pub end: usize,
    pub anchor: MemberFamilyPhysicalAnchor,
}

/// Why a region of the class source text has no full instruction/metadata origin mapping.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClassSourceMapGapKind {
    UnspelledDeclaration,
    MethodNotProduced,
    MethodFallback,
    MethodSourceMapStopped,
    ProjectedMethodBodyUnmapped,
    MemberTableTruncated,
    MappingBudgetTruncated,
}

/// An explicit mapping gap bound to the class source unit.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ClassSourceMapGap {
    pub kind: ClassSourceMapGapKind,
    pub range: Option<Range<usize>>,
    pub anchor: Option<MemberFamilyPhysicalAnchor>,
    pub reason: String,
}

/// Outcome of optional budget-checked class-source-map materialization.
///
/// When `stopped` is `Some(err)`, `map` still carries the valid bound prefix with
/// [`ClassSourceMapState::Partial`] and a [`ClassSourceMapGapKind::MappingBudgetTruncated`] gap,
/// and the caller's already-published class text is never modified.
#[derive(Clone, Debug)]
pub struct MaterializedClassSourceMap {
    pub map: ClassSourceMap,
    pub stopped: Option<ReaderError>,
}

/// Half-open UTF-8 byte ranges bound to one finished class source text via BLAKE3 digest.
///
/// Carries:
/// - `records`: derived projections (multi-physical-owner `DerivedOrigin`) and translated
///   `MethodBodyOrigin` (`MethodBciOrigin`) spans,
/// - `metadata`: metadata-backed declaration spans (`ClassHeader`, `FieldDeclaration`,
///   `MethodDeclaration`) with zero fabricated BCI,
/// - `gaps`: explicit unmapped/degraded/truncated ranges,
/// - `state`: explicit `NotRequested` / `Complete` / `Partial`,
/// - `digest`: `blake3::hash(text.as_bytes())`, verified against every span boundary before binding.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClassSourceMap {
    state: ClassSourceMapState,
    records: Vec<MemberFamilyDerivedProjection>,
    metadata: Vec<ClassSourceMetadataOrigin>,
    gaps: Vec<ClassSourceMapGap>,
    digest: [u8; 32],
}

impl Default for ClassSourceMap {
    fn default() -> Self {
        Self::bind("", Vec::new()).expect("an empty record list binds")
    }
}

fn valid_utf8_range(text: &str, start: usize, end: usize) -> bool {
    start <= end && text.get(start..end).is_some()
}

fn map_stop_code(error: &ReaderError) -> String {
    match error {
        ReaderError::BudgetExceeded { dimension, .. } => {
            format!("budget_exceeded_{}", budget_dimension_code(*dimension))
        }
        ReaderError::Cancelled { .. } => "cancelled".to_owned(),
        ReaderError::Unsupported { code, .. } | ReaderError::InvalidInput { code, .. } => {
            code.clone()
        }
        ReaderError::Io { .. } => "io_error".to_owned(),
    }
}

impl ClassSourceMap {
    pub fn state(&self) -> &ClassSourceMapState {
        &self.state
    }

    pub fn records(&self) -> &[MemberFamilyDerivedProjection] {
        &self.records
    }

    pub fn metadata(&self) -> &[ClassSourceMetadataOrigin] {
        &self.metadata
    }

    pub fn gaps(&self) -> &[ClassSourceMapGap] {
        &self.gaps
    }

    pub fn digest(&self) -> [u8; 32] {
        self.digest
    }

    /// Identify a placed first-pass method whose body has no origin in this class map.
    /// `text` is the bound class text, and `projected` is the committed member row's text.
    pub fn projected_method_body_gap(
        &self,
        text: &str,
        method: &PhysicalMethodId,
        projected: &str,
    ) -> Option<ClassSourceMapGap> {
        let declaration = self.metadata.iter().find(|entry| {
            entry.kind == ClassSourceMetadataKind::MethodDeclaration
                && matches!(&entry.anchor, MemberFamilyPhysicalAnchor::MethodSignature { method: member }
                    if member == method)
                && text.get(entry.start..entry.end) == Some(projected)
        })?;
        let has_body_origin = self.records.iter().any(|record| {
            record.kind == MemberFamilyDerivedKind::MethodBodyOrigin
                && declaration.start <= record.start
                && record.end <= declaration.end
                && record.anchors.iter().any(|anchor| {
                    matches!(anchor, MemberFamilyPhysicalAnchor::MethodPoint { method: member, .. }
                        if member == method)
                })
        });
        if has_body_origin {
            return None;
        }
        Some(ClassSourceMapGap {
            kind: ClassSourceMapGapKind::ProjectedMethodBodyUnmapped,
            range: None,
            anchor: Some(declaration.anchor.clone()),
            reason: "projected method body has no class source mapping".to_owned(),
        })
    }

    /// Bind derived/body `records` to `text` in [`ClassSourceMapState::NotRequested`] state when
    /// every span is ordered and lands on UTF-8 character boundaries of `text`.
    pub fn bind(text: &str, records: Vec<MemberFamilyDerivedProjection>) -> Option<Self> {
        Self::bind_full(
            text,
            ClassSourceMapState::NotRequested,
            records,
            Vec::new(),
            Vec::new(),
        )
    }

    /// Bind full class-source mapping data (`state`, `records`, `metadata`, `gaps`) to `text`,
    /// rejecting any reversed, out-of-bounds, or mid-UTF-8-scalar span before hashing `text`.
    pub fn bind_full(
        text: &str,
        state: ClassSourceMapState,
        records: Vec<MemberFamilyDerivedProjection>,
        metadata: Vec<ClassSourceMetadataOrigin>,
        gaps: Vec<ClassSourceMapGap>,
    ) -> Option<Self> {
        let records_ok = records
            .iter()
            .all(|record| valid_utf8_range(text, record.start, record.end));
        let metadata_ok = metadata
            .iter()
            .all(|entry| valid_utf8_range(text, entry.start, entry.end));
        let gaps_ok = gaps.iter().all(|gap| {
            gap.range
                .as_ref()
                .is_none_or(|range| valid_utf8_range(text, range.start, range.end))
        });
        (records_ok && metadata_ok && gaps_ok).then_some(Self {
            state,
            records,
            metadata,
            gaps,
            digest: *blake3::hash(text.as_bytes()).as_bytes(),
        })
    }

    /// Materialize optional class-level source map entries (`records`, `metadata`, `gaps`) under
    /// `budget` (`CountedBudgetDimension::IrItems`, 1 item per optional entry).
    ///
    /// Text is already committed and immutable; a budget or cancellation stop never alters `text`
    /// and instead returns the valid bound prefix with [`ClassSourceMapState::Partial`] plus a
    /// [`ClassSourceMapGapKind::MappingBudgetTruncated`] gap and `stopped = Some(err)`.
    pub fn materialize_with_budget(
        text: &str,
        essential_records: Vec<MemberFamilyDerivedProjection>,
        optional_records: Vec<MemberFamilyDerivedProjection>,
        metadata: Vec<ClassSourceMetadataOrigin>,
        mut gaps: Vec<ClassSourceMapGap>,
        base_incomplete_reason: Option<String>,
        budget: &mut Budget,
    ) -> MaterializedClassSourceMap {
        let digest = *blake3::hash(text.as_bytes()).as_bytes();
        let mut accepted_records: Vec<MemberFamilyDerivedProjection> = essential_records
            .into_iter()
            .filter(|record| valid_utf8_range(text, record.start, record.end))
            .collect();
        let mut accepted_metadata = Vec::new();
        gaps.retain(|gap| {
            gap.range
                .as_ref()
                .is_none_or(|range| valid_utf8_range(text, range.start, range.end))
        });

        let mut stopped: Option<ReaderError> = None;
        let mut omitted: u64 = 0;

        let mut opt_iter = optional_records.into_iter().peekable();
        while let Some(record) = opt_iter.next() {
            if !valid_utf8_range(text, record.start, record.end) {
                continue;
            }
            if let Err(err) = budget
                .poll()
                .and_then(|()| budget.charge(CountedBudgetDimension::IrItems, 1))
            {
                omitted = omitted.saturating_add(1);
                omitted = omitted.saturating_add(u64::try_from(opt_iter.len()).unwrap_or(u64::MAX));
                omitted = omitted.saturating_add(u64::try_from(metadata.len()).unwrap_or(u64::MAX));
                stopped = Some(err);
                break;
            }
            accepted_records.push(record);
        }

        if stopped.is_none() {
            let mut meta_iter = metadata.into_iter().peekable();
            while let Some(entry) = meta_iter.next() {
                if !valid_utf8_range(text, entry.start, entry.end) {
                    continue;
                }
                if let Err(err) = budget
                    .poll()
                    .and_then(|()| budget.charge(CountedBudgetDimension::IrItems, 1))
                {
                    omitted = omitted.saturating_add(1);
                    omitted =
                        omitted.saturating_add(u64::try_from(meta_iter.len()).unwrap_or(u64::MAX));
                    stopped = Some(err);
                    break;
                }
                accepted_metadata.push(entry);
            }
        }

        let state = if let Some(err) = &stopped {
            let code = map_stop_code(err);
            gaps.push(ClassSourceMapGap {
                kind: ClassSourceMapGapKind::MappingBudgetTruncated,
                range: None,
                anchor: None,
                reason: format!(
                    "class source map materialization stopped ({code}); {omitted} record(s) omitted"
                ),
            });
            ClassSourceMapState::Partial {
                reason: code,
                omitted_records: omitted,
            }
        } else if let Some(reason) = base_incomplete_reason {
            ClassSourceMapState::Partial {
                reason,
                omitted_records: 0,
            }
        } else {
            ClassSourceMapState::Complete
        };

        MaterializedClassSourceMap {
            map: Self {
                state,
                records: accepted_records,
                metadata: accepted_metadata,
                gaps,
                digest,
            },
            stopped,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jarde_reader::budget::{BudgetDimension, CancellationToken, Limits};
    use jarde_reader::model::{
        ClassBytesId, Digest, PhysicalClassLocation, PhysicalDefinitionId, PhysicalVariant,
        SnapshotId,
    };

    fn def(name: &str) -> PhysicalDefinitionId {
        PhysicalDefinitionId {
            location: PhysicalClassLocation::StandaloneRoot {
                snapshot: SnapshotId(name.to_owned()),
            },
            class_bytes: ClassBytesId {
                digest: Digest(format!("{name}-digest")),
                length: 16,
            },
            variant: PhysicalVariant::Base,
        }
    }

    #[test]
    fn bind_full_validates_non_bmp_utf8_boundaries_for_records_metadata_and_gaps() {
        // `𐐀` (U+10400) is 4 UTF-8 bytes; `"class 𐐀 {}"` has `𐐀` at bytes 6..10.
        let text = "class \u{10400} {}";
        let anchor = MemberFamilyPhysicalAnchor::ClassDefinition {
            definition: def("deseret"),
        };

        // Mid-scalar metadata span (6..8 cuts U+10400 in half) must be rejected.
        assert!(
            ClassSourceMap::bind_full(
                text,
                ClassSourceMapState::Complete,
                Vec::new(),
                vec![ClassSourceMetadataOrigin {
                    kind: ClassSourceMetadataKind::ClassHeader,
                    start: 6,
                    end: 8,
                    anchor: anchor.clone(),
                }],
                Vec::new(),
            )
            .is_none()
        );

        // Mid-scalar gap range must be rejected.
        assert!(
            ClassSourceMap::bind_full(
                text,
                ClassSourceMapState::Complete,
                Vec::new(),
                Vec::new(),
                vec![ClassSourceMapGap {
                    kind: ClassSourceMapGapKind::UnspelledDeclaration,
                    range: Some(7..10),
                    anchor: Some(anchor.clone()),
                    reason: "bad boundary".to_owned(),
                }],
            )
            .is_none()
        );

        // Exact UTF-8 scalar boundary binds and hashes `text`.
        let map = ClassSourceMap::bind_full(
            text,
            ClassSourceMapState::Complete,
            Vec::new(),
            vec![ClassSourceMetadataOrigin {
                kind: ClassSourceMetadataKind::ClassHeader,
                start: 0,
                end: 10,
                anchor,
            }],
            Vec::new(),
        )
        .expect("exact 4-byte scalar boundary binds");
        assert_eq!(map.state(), &ClassSourceMapState::Complete);
        assert_eq!(map.digest(), *blake3::hash(text.as_bytes()).as_bytes());
        assert_eq!(
            &text[map.metadata()[0].start..map.metadata()[0].end],
            "class \u{10400}"
        );
    }

    #[test]
    fn materialize_with_budget_truncates_gracefully_and_preserves_bound_prefix() {
        let text = "class Host {\n    int a;\n    int b;\n}\n";
        let owner = def("host");
        let meta = vec![
            ClassSourceMetadataOrigin {
                kind: ClassSourceMetadataKind::ClassHeader,
                start: 0,
                end: 12,
                anchor: MemberFamilyPhysicalAnchor::ClassDefinition {
                    definition: owner.clone(),
                },
            },
            ClassSourceMetadataOrigin {
                kind: ClassSourceMetadataKind::FieldDeclaration,
                start: 17,
                end: 23,
                anchor: MemberFamilyPhysicalAnchor::ClassDefinition {
                    definition: owner.clone(),
                },
            },
            ClassSourceMetadataOrigin {
                kind: ClassSourceMetadataKind::FieldDeclaration,
                start: 28,
                end: 34,
                anchor: MemberFamilyPhysicalAnchor::ClassDefinition { definition: owner },
            },
        ];

        // Allow only 2 IrItems: 2 metadata records materialize, 3rd stops with explicit Partial + gap.
        let mut budget = Budget::new(Limits {
            ir_items: 2,
            elapsed_millis: u64::MAX,
            ..Limits::default()
        });
        let materialized = ClassSourceMap::materialize_with_budget(
            text,
            Vec::new(),
            Vec::new(),
            meta.clone(),
            Vec::new(),
            None,
            &mut budget,
        );
        assert!(matches!(
            materialized.stopped,
            Some(ReaderError::BudgetExceeded {
                dimension: BudgetDimension::IrItems,
                ..
            })
        ));
        assert_eq!(materialized.map.metadata().len(), 2);
        assert_eq!(
            materialized.map.state(),
            &ClassSourceMapState::Partial {
                reason: "budget_exceeded_ir_items".to_owned(),
                omitted_records: 1,
            }
        );
        assert!(
            materialized
                .map
                .gaps()
                .iter()
                .any(|gap| { gap.kind == ClassSourceMapGapKind::MappingBudgetTruncated })
        );
        assert_eq!(
            materialized.map.digest(),
            *blake3::hash(text.as_bytes()).as_bytes()
        );

        // Cancelled token stops before charging any IrItem and still returns a valid bound map.
        let token = CancellationToken::new();
        token.cancel();
        let mut cancelled = Budget::with_cancellation_token(
            Limits {
                ir_items: 100,
                elapsed_millis: u64::MAX,
                ..Limits::default()
            },
            token,
        );
        let materialized = ClassSourceMap::materialize_with_budget(
            text,
            Vec::new(),
            Vec::new(),
            meta,
            Vec::new(),
            None,
            &mut cancelled,
        );
        assert!(matches!(
            materialized.stopped,
            Some(ReaderError::Cancelled { .. })
        ));
        assert_eq!(cancelled.usage().ir_items, 0);
        assert_eq!(materialized.map.metadata().len(), 0);
        assert_eq!(
            materialized.map.state(),
            &ClassSourceMapState::Partial {
                reason: "cancelled".to_owned(),
                omitted_records: 3,
            }
        );
    }
}
