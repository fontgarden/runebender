// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Capture and replay canonical history through the project model.

use super::*;

impl Project {
    /// Capture canonical metadata for the complete current source set.
    ///
    /// Stable source identities make the snapshot independent of display order.
    pub fn capture_document_source_metadata(&self) -> CanonicalSourceMetadataSnapshot {
        self.variable.source_metadata_snapshot()
    }

    /// Capture the complete canonical source-metadata set before a history transaction.
    pub fn begin_document_source_metadata_history(&self) -> CanonicalSourceMetadataSnapshot {
        self.capture_document_source_metadata()
    }

    /// Record the live source-metadata set after a completed transaction.
    pub fn record_document_source_metadata_history(
        &mut self,
        before: CanonicalSourceMetadataSnapshot,
    ) -> bool {
        let after = self.capture_document_source_metadata();
        self.edit_transaction_history.record_pair(
            "Edit source metadata",
            Checkpoint::Metadata(before),
            Checkpoint::Metadata(after),
        )
    }

    /// Extend the newest source-metadata history transaction with the live state.
    pub fn coalesce_document_source_metadata_history(
        &mut self,
        previous: &CanonicalSourceMetadataSnapshot,
    ) -> bool {
        let after = self.capture_document_source_metadata();
        self.edit_transaction_history.coalesce(
            &Checkpoint::Metadata(previous.clone()),
            Checkpoint::Metadata(after),
        )
    }

    /// Drop the newest source-metadata undo transaction.
    pub fn discard_document_source_metadata_history(&mut self) -> bool {
        self.edit_transaction_history.discard(Scope::Metadata)
    }

    /// Whether Project-owned source-metadata history can replay in `direction`.
    pub fn can_replay_document_source_metadata_history(
        &self,
        direction: crate::font::history::HistoryDirection,
    ) -> bool {
        self.document_source_metadata_history_depth(direction) != 0
    }

    /// Number of Project-owned source-metadata steps available in `direction`.
    pub fn document_source_metadata_history_depth(
        &self,
        direction: crate::font::history::HistoryDirection,
    ) -> usize {
        self.edit_transaction_history
            .depth(Scope::Metadata, direction)
    }

    /// Replay one Project-owned whole-source metadata transaction.
    pub fn replay_document_source_metadata_history(
        &mut self,
        direction: crate::font::history::HistoryDirection,
    ) -> Result<
        DocumentHistoryReplayOutcome,
        crate::font::history::HistoryReplayError<DocumentSourceMetadataHistoryError>,
    > {
        self.replay_checkpoint(Scope::Metadata, direction)
            .map_err(|_| crate::font::history::HistoryReplayError::Stale)
    }

    /// Forget all Project-owned source-metadata history.
    pub fn clear_document_source_metadata_history(&mut self) {
        self.edit_transaction_history.clear(Scope::Metadata);
    }

    /// Restore all canonical source metadata only when the live snapshot still matches.
    ///
    /// Source-set mismatches and stale values leave the document, revision and compatibility
    /// projections unchanged. A changed replacement commits once and refreshes every affected
    /// source projection.
    pub fn restore_document_source_metadata_if_current(
        &mut self,
        expected: &CanonicalSourceMetadataSnapshot,
        replacement: CanonicalSourceMetadataSnapshot,
    ) -> Result<DocumentEditOutcome, DocumentSourceMetadataHistoryError> {
        let metrics_changed = expected.metrics_changed(&replacement);
        let affected = self
            .variable
            .restore_source_metadata_if_current(expected, replacement)
            .map_err(|error| match error {
                SourceMetadataRestoreError::SourceSetMismatch => {
                    DocumentSourceMetadataHistoryError::SourceSetMismatch
                }
                SourceMetadataRestoreError::Stale => DocumentSourceMetadataHistoryError::Stale,
            })?;
        if affected.is_empty() {
            return Ok(DocumentEditOutcome::Unchanged {
                revision: self.variable.revision,
            });
        }
        for source in &affected {
            self.record_source_metadata_change(*source);
        }
        Ok(DocumentEditOutcome::Changed {
            revision: self.variable.revision,
            change: DocumentChange {
                affected_layers: Vec::new(),
                dependent_layers: Vec::new(),
                source_metadata: affected,
                geometry: false,
                metrics: metrics_changed,
                metadata: true,
                compilation: true,
            },
        })
    }

    /// Capture one complete canonical layer for undo, redo or guarded replacement.
    ///
    /// The opaque snapshot contains Babelfont geometry and exact preservation extensions without
    /// constructing a UFO glyph.
    pub fn capture_document_layer(
        &self,
        address: &GlyphLayerAddress,
    ) -> Option<crate::font::CanonicalLayerSnapshot> {
        self.variable.layer_snapshot(address)
    }

    /// Capture one canonical layer before a Project-owned history transaction.
    pub fn begin_document_layer_history(
        &self,
        address: &GlyphLayerAddress,
    ) -> Result<crate::font::CanonicalLayerSnapshot, DocumentHistoryError> {
        self.capture_document_layer(address)
            .ok_or_else(|| DocumentHistoryError::MissingLayer(address.clone()))
    }

    /// Record the live layer after a completed Project-owned history transaction.
    pub fn record_document_layer_history(
        &mut self,
        address: &GlyphLayerAddress,
        before: crate::font::CanonicalLayerSnapshot,
    ) -> Result<bool, DocumentHistoryError> {
        if before.address() != address {
            return Err(DocumentHistoryError::AddressMismatch(address.clone()));
        }
        let after = self.begin_document_layer_history(address)?;
        Ok(self.edit_transaction_history.record_pair(
            "Edit glyph layer",
            Checkpoint::Layer(before),
            Checkpoint::Layer(after),
        ))
    }

    /// Extend the newest history step with the live result of a repeated gesture edit.
    pub fn coalesce_document_layer_history(
        &mut self,
        address: &GlyphLayerAddress,
        previous: &crate::font::CanonicalLayerSnapshot,
    ) -> Result<bool, DocumentHistoryError> {
        if previous.address() != address {
            return Err(DocumentHistoryError::AddressMismatch(address.clone()));
        }
        let after = self.begin_document_layer_history(address)?;
        Ok(self.edit_transaction_history.coalesce(
            &Checkpoint::Layer(previous.clone()),
            Checkpoint::Layer(after),
        ))
    }

    /// Drop the newest undo step for an operation that produced no usable edit.
    pub fn discard_document_layer_history(&mut self, address: &GlyphLayerAddress) -> bool {
        self.edit_transaction_history.discard(Scope::Layer(address))
    }

    /// Whether one addressed Project-owned layer pile can replay in `direction`.
    pub fn can_replay_document_layer_history(
        &self,
        address: &GlyphLayerAddress,
        direction: crate::font::history::HistoryDirection,
    ) -> bool {
        self.document_layer_history_depth(address, direction) != 0
    }

    /// Number of Project-owned layer steps available in `direction`.
    pub fn document_layer_history_depth(
        &self,
        address: &GlyphLayerAddress,
        direction: crate::font::history::HistoryDirection,
    ) -> usize {
        if self
            .document_layer(&address.glyph, &address.layer)
            .is_some()
        {
            self.edit_transaction_history
                .depth(Scope::Layer(address), direction)
        } else {
            0
        }
    }

    /// Replay one Project-owned canonical layer step with its exact invalidation scope.
    pub fn replay_document_layer_history(
        &mut self,
        address: &GlyphLayerAddress,
        direction: crate::font::history::HistoryDirection,
    ) -> Result<
        DocumentHistoryReplayOutcome,
        crate::font::history::HistoryReplayError<DocumentHistoryError>,
    > {
        if self
            .document_layer(&address.glyph, &address.layer)
            .is_none()
        {
            return Err(crate::font::history::HistoryReplayError::Apply(
                DocumentHistoryError::MissingLayer(address.clone()),
            ));
        }
        self.replay_checkpoint(Scope::Layer(address), direction)
            .map_err(|_| crate::font::history::HistoryReplayError::Stale)
    }

    /// Move all Project-owned layer histories during one committed glyph rename.
    pub fn rename_document_layer_history_glyph(&mut self, old: &str, new: &str) -> bool {
        self.edit_transaction_history.rename_glyph(old, new)
    }

    /// Forget every Project-owned layer history for a permanently removed glyph.
    pub fn clear_document_layer_history_glyph(&mut self, name: &str) {
        self.edit_transaction_history.clear_glyph(name);
    }

    /// Forget one Project-owned layer history pile after permanent layer removal.
    pub fn clear_document_layer_history(&mut self, address: &GlyphLayerAddress) {
        self.edit_transaction_history.clear(Scope::Layer(address));
    }

    /// Restore a canonical layer only when its live state still equals `expected`.
    ///
    /// Missing, stale and address-mismatched snapshots leave document contents, revisions and
    /// history unchanged. A changed restore advances the canonical revision once and publishes
    /// its normal invalidation scope.
    pub fn restore_document_layer_if_current(
        &mut self,
        address: &GlyphLayerAddress,
        expected: &crate::font::CanonicalLayerSnapshot,
        replacement: crate::font::CanonicalLayerSnapshot,
    ) -> Result<DocumentEditOutcome, DocumentHistoryError> {
        let current = self
            .variable
            .layer_snapshot(address)
            .ok_or_else(|| DocumentHistoryError::MissingLayer(address.clone()))?;
        if expected.address() != address || replacement.address() != address {
            return Err(DocumentHistoryError::AddressMismatch(address.clone()));
        }
        if &current != expected {
            return Err(DocumentHistoryError::StaleLayer(address.clone()));
        }
        let (layer, preserved) = replacement.into_parts();
        let draft = crate::font::LayerEditDraft::new(layer, preserved);
        let Some(delta) = self
            .variable
            .commit_layer_edit(&address.glyph, &address.layer, draft)
        else {
            return Ok(DocumentEditOutcome::Unchanged {
                revision: self.variable.revision,
            });
        };
        let change = DocumentChange {
            affected_layers: vec![address.clone()],
            dependent_layers: self.variable.dependent_component_layers(&address.glyph),
            source_metadata: Vec::new(),
            geometry: delta.geometry,
            metrics: delta.metrics,
            metadata: delta.metadata,
            compilation: true,
        };
        self.record_layer_change(&address.glyph, &address.layer);
        Ok(DocumentEditOutcome::Changed {
            revision: self.variable.revision,
            change,
        })
    }
}
