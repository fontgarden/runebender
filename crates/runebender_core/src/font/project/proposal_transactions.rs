// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Guarded Project commit for complete canonical proposal batches.

use super::*;
use crate::font::CanonicalSourceStructureSnapshot;

/// One fully staged proposal layer guarded by the complete canonical source structure.
#[derive(Clone, Debug)]
pub(in crate::font) struct CanonicalProposalTransaction {
    base: CanonicalSourceStructureSnapshot,
    replacement: CanonicalSourceStructureSnapshot,
    source: SourceId,
    affected: Vec<GlyphLayerAddress>,
}

impl Project {
    /// Stage every proposal glyph without changing the project or its histories.
    pub(in crate::font) fn begin_proposal_transaction(
        &self,
        source: SourceId,
        foreground: &LayerId,
        target: &LayerId,
        staged: Vec<(String, super::super::LayerEditDraft)>,
    ) -> Result<CanonicalProposalTransaction, String> {
        let base = self.variable.source_structure_snapshot();
        let mut replacement = base.clone();
        let affected = replacement.stage_proposal_layers(source, foreground, target, staged)?;
        Ok(CanonicalProposalTransaction {
            base,
            replacement,
            source,
            affected,
        })
    }

    /// Remove validated scratch glyphs without putting installation bookkeeping in the foreground history.
    pub(in crate::font) fn consume_proposal_glyphs(
        &mut self,
        layer: &LayerId,
        glyphs: &[String],
    ) -> Result<bool, String> {
        if glyphs.is_empty() {
            return Ok(false);
        }
        let source = self
            .source_index(layer.source)
            .ok_or("unknown proposal source")?;
        if self.variable.default_layer_name(layer.source) == Some(&layer.name)
            || !self.variable.source_contains_layer(layer)
            || glyphs
                .iter()
                .any(|glyph| self.document_layer(glyph, layer).is_none())
        {
            return Err("proposal layer changed before cleanup".into());
        }
        for glyph in glyphs {
            let removed = self.variable.remove_layer(glyph, layer);
            debug_assert!(removed, "validated unique proposal glyph");
        }
        let removed = self.variable.remove_empty_layer_container(layer);
        if !removed {
            self.variable.revision = self.variable.revision.wrapping_add(1);
        }
        self.sources[source].dirty = true;
        Ok(removed)
    }

    /// Commit a complete proposal layer if its captured source structure is still current.
    pub(in crate::font) fn commit_proposal_transaction(
        &mut self,
        transaction: CanonicalProposalTransaction,
    ) -> Result<Vec<GlyphLayerAddress>, String> {
        let changed = self
            .variable
            .restore_source_structure_if_current(&transaction.base, transaction.replacement)
            .map_err(|_| "canonical source structure changed after proposal planning")?;
        if !changed {
            return Err("proposal transaction made no change".into());
        }
        let index = self
            .source_index(transaction.source)
            .expect("validated proposal source remains present");
        self.sources[index].dirty = true;
        self.compute_compat();
        Ok(transaction.affected)
    }
}
