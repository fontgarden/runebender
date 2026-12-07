// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Chronological document transactions shared by ordinary and addressed history commands.

use super::*;
use crate::font::history::{HistoryReplayError, HistoryReplayOutcome};
use crate::font::model::designspace::CanonicalDesignspace;
use crate::font::project::sources::SourceFrame;

#[derive(Clone, Debug, PartialEq)]
pub(in crate::font::project) enum Checkpoint {
    Layer(CanonicalLayerSnapshot),
    Metadata(CanonicalSourceMetadataSnapshot),
    Sources(SourceFrame),
    Glyphs(SourceFrame, Option<String>),
    Hoi(CanonicalDesignspace),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::font::project) enum Scope<'a> {
    Layer(&'a GlyphLayerAddress),
    Metadata,
    Sources,
    Glyphs,
    Hoi,
}

impl Checkpoint {
    fn scope(&self) -> Scope<'_> {
        match self {
            Self::Layer(snapshot) => Scope::Layer(snapshot.address()),
            Self::Metadata(_) => Scope::Metadata,
            Self::Sources(_) => Scope::Sources,
            Self::Glyphs(..) => Scope::Glyphs,
            Self::Hoi(_) => Scope::Hoi,
        }
    }

    pub(super) fn matches(&self, project: &Project) -> bool {
        match self {
            Self::Layer(snapshot) => {
                project.variable.layer_matches_snapshot(snapshot) == Some(true)
            }
            Self::Metadata(snapshot) => &project.capture_document_source_metadata() == snapshot,
            Self::Sources(frame) | Self::Glyphs(frame, _) => frame.matches(project),
            Self::Hoi(designspace) => project.document_designspace() == Some(designspace),
        }
    }

    pub(super) fn restore(
        &self,
        project: &mut Project,
        expected: &Self,
    ) -> Result<DocumentChange, DocumentEditTransactionError> {
        let invalid = |message: String| DocumentEditTransactionError::Invalid(message);
        let outcome = match (expected, self) {
            (Self::Layer(old), Self::Layer(new)) => project
                .restore_document_layer_if_current(old.address(), old, new.clone())
                .map_err(|error| invalid(error.to_string()))?,
            (Self::Metadata(old), Self::Metadata(new)) => project
                .restore_document_source_metadata_if_current(old, new.clone())
                .map_err(|error| invalid(error.to_string()))?,
            (Self::Sources(old), Self::Sources(new))
            | (Self::Glyphs(old, _), Self::Glyphs(new, _)) => {
                new.restore_if_current(project, old).map_err(invalid)?;
                return Ok(structural_change(project));
            }
            (Self::Hoi(old), Self::Hoi(new)) => {
                project.restore_hoi_checkpoint(old, new).map_err(invalid)?;
                return Ok(DocumentChange {
                    geometry: true,
                    metrics: false,
                    metadata: true,
                    compilation: true,
                    affected_layers: Vec::new(),
                    dependent_layers: Vec::new(),
                    source_metadata: Vec::new(),
                });
            }
            _ => unreachable!("a recorded step has matching checkpoint kinds"),
        };
        match outcome {
            DocumentEditOutcome::Changed { change, .. } => Ok(change),
            DocumentEditOutcome::Unchanged { .. } => {
                Err(invalid("unchanged history replay".into()))
            }
        }
    }
}

fn structural_change(project: &Project) -> DocumentChange {
    DocumentChange {
        geometry: true,
        metrics: true,
        metadata: true,
        compilation: true,
        affected_layers: Vec::new(),
        dependent_layers: Vec::new(),
        source_metadata: project.variable.source_ids.clone(),
    }
}

impl EditHistoryContents {
    pub(super) fn supersedes(&self, scope: Scope<'_>) -> bool {
        match self {
            Self::Checkpoint(pair) => scope == pair.0.scope(),
            Self::Layers(edits) => edits
                .iter()
                .any(|edit| scope == Scope::Layer(edit.before.address())),
            Self::Background(edit) => edit
                .reads
                .iter()
                .map(CanonicalLayerSnapshot::address)
                .chain(edit.writes.iter().map(|write| &write.address))
                .any(|address| scope == Scope::Layer(address)),
        }
    }
}

impl EditHistoryEntry {
    fn available(&self, direction: HistoryDirection) -> bool {
        matches!(
            (direction, self.state),
            (HistoryDirection::Undo, EditHistoryGroupState::Applied)
                | (HistoryDirection::Redo, EditHistoryGroupState::Undone)
        )
    }

    pub(super) fn scope(&self) -> Option<Scope<'_>> {
        match &self.contents {
            EditHistoryContents::Checkpoint(pair) => Some(pair.0.scope()),
            EditHistoryContents::Background(_) | EditHistoryContents::Layers(_) => None,
        }
    }
}

impl EditTransactionHistory {
    pub(in crate::font::project) fn record_pair(
        &mut self,
        name: &str,
        before: Checkpoint,
        after: Checkpoint,
    ) -> bool {
        if before == after {
            return false;
        }
        self.record_contents(
            name.into(),
            EditHistoryContents::Checkpoint(Box::new((before, after))),
        );
        true
    }

    pub(in crate::font::project) fn depth(
        &self,
        scope: Scope<'_>,
        direction: HistoryDirection,
    ) -> usize {
        self.groups
            .iter()
            .filter(|entry| entry.available(direction) && entry.scope() == Some(scope))
            .count()
    }

    fn index(&self, scope: Option<Scope<'_>>, direction: HistoryDirection) -> Option<usize> {
        let mut entries = self.groups.iter();
        let eligible = |entry: &EditHistoryEntry| {
            entry.available(direction)
                && scope.map_or(!entry.addressed_only, |scope| entry.scope() == Some(scope))
        };
        match direction {
            HistoryDirection::Undo => entries.rposition(eligible),
            HistoryDirection::Redo => entries.position(eligible),
        }
    }

    pub(in crate::font::project) fn coalesce(
        &mut self,
        previous: &Checkpoint,
        after: Checkpoint,
    ) -> bool {
        let Some(entry) = self.groups.back_mut() else {
            return false;
        };
        let EditHistoryContents::Checkpoint(pair) = &mut entry.contents else {
            return false;
        };
        if entry.state != EditHistoryGroupState::Applied || &pair.1 != previous {
            return false;
        }
        pair.1 = after;
        if pair.0 == pair.1 {
            self.groups.pop_back();
        }
        true
    }

    pub(in crate::font::project) fn discard(&mut self, scope: Scope<'_>) -> bool {
        let Some(index) = self.index(Some(scope), HistoryDirection::Undo) else {
            return false;
        };
        self.groups.remove(index);
        true
    }

    pub(in crate::font::project) fn clear(&mut self, scope: Scope<'_>) {
        self.groups.retain(|entry| entry.scope() != Some(scope));
    }

    pub(in crate::font::project) fn clear_glyph(&mut self, name: &str) {
        self.groups.retain(
            |entry| !matches!(entry.scope(), Some(Scope::Layer(address)) if address.glyph == name),
        );
    }

    pub(in crate::font::project) fn rename_glyph(&mut self, old: &str, new: &str) -> bool {
        if old == new || self.groups.iter().any(|entry| matches!(entry.scope(), Some(Scope::Layer(address)) if address.glyph == new)) {
            return false;
        }
        for entry in &mut self.groups {
            if let EditHistoryContents::Checkpoint(pair) = &mut entry.contents
                && let (Checkpoint::Layer(before), Checkpoint::Layer(after)) = &mut **pair
                && before.address().glyph == old
            {
                let address = before.address().clone();
                let new_address = GlyphLayerAddress {
                    glyph: new.into(),
                    layer: address.layer.clone(),
                };
                let moved_before = before.rebind_glyph(&address, &new_address);
                let moved_after = after.rebind_glyph(&address, &new_address);
                debug_assert!(
                    moved_before && moved_after,
                    "both snapshots address the renamed glyph"
                );
            }
        }
        true
    }
}

impl Project {
    /// Next retained transaction in chronological undo or redo order.
    pub fn next_document_history_group(
        &self,
        direction: HistoryDirection,
    ) -> Option<EditHistoryGroupId> {
        let history = &self.edit_transaction_history;
        Some(history.groups[history.index(None, direction)?].id)
    }

    /// Retained transactions in the order ordinary undo or redo would visit them.
    pub fn document_history_groups(
        &self,
        direction: HistoryDirection,
    ) -> impl Iterator<Item = EditHistoryGroupId> + '_ {
        let groups = &self.edit_transaction_history.groups;
        (0..groups.len())
            .map(move |index| match direction {
                HistoryDirection::Undo => &groups[groups.len() - index - 1],
                HistoryDirection::Redo => &groups[index],
            })
            .filter(move |entry| !entry.addressed_only && entry.available(direction))
            .map(|entry| entry.id)
    }

    /// Addresses directly edited by an ordinary layer, background, or multi-layer transaction.
    pub fn document_history_group_layers(
        &self,
        group: EditHistoryGroupId,
    ) -> Vec<&GlyphLayerAddress> {
        let Some(entry) = self.edit_transaction_history.entry(group) else {
            return Vec::new();
        };
        match &entry.contents {
            EditHistoryContents::Layers(edits) => {
                edits.iter().map(|edit| edit.before.address()).collect()
            }
            EditHistoryContents::Background(edit) => {
                edit.writes.iter().map(|write| &write.address).collect()
            }
            EditHistoryContents::Checkpoint(pair) => match &pair.0 {
                Checkpoint::Layer(snapshot) => vec![snapshot.address()],
                _ => Vec::new(),
            },
        }
    }

    /// Whether replay changes the document's source, layer, or glyph inventory.
    pub fn document_history_changes_structure(&self, group: EditHistoryGroupId) -> bool {
        self.edit_transaction_history
            .entry(group)
            .is_some_and(|entry| matches!(entry.scope(), Some(Scope::Sources | Scope::Glyphs)))
    }

    /// Original and new names for a retained glyph rename, in forward order.
    pub fn document_history_renamed_glyph(
        &self,
        group: EditHistoryGroupId,
    ) -> Option<(&str, &str)> {
        let EditHistoryContents::Checkpoint(pair) =
            &self.edit_transaction_history.entry(group)?.contents
        else {
            return None;
        };
        let (Checkpoint::Glyphs(_, Some(old)), Checkpoint::Glyphs(_, Some(new))) = &**pair else {
            return None;
        };
        Some((old, new))
    }

    /// Give the most recent recorded action its editor command label.
    pub fn name_latest_document_history_group(&mut self, name: &str) {
        if let Some(entry) = self.edit_transaction_history.groups.back_mut()
            && entry.state == EditHistoryGroupState::Applied
        {
            entry.name = name.to_owned();
        }
    }

    pub(in crate::font::project) fn replay_checkpoint(
        &mut self,
        scope: Scope<'_>,
        direction: HistoryDirection,
    ) -> Result<DocumentHistoryReplayOutcome, DocumentEditTransactionError> {
        let history = &self.edit_transaction_history;
        let Some(index) = history.index(Some(scope), direction) else {
            return Ok(DocumentHistoryReplayOutcome::Empty {
                revision: self.variable.revision,
            });
        };
        let outcome =
            self.replay_document_edit_history_group(history.groups[index].id, direction)?;
        Ok(DocumentHistoryReplayOutcome::Changed {
            revision: outcome.after_revision,
            change: outcome.change,
        })
    }

    pub(in crate::font) fn record_hoi_checkpoint(
        &mut self,
        before: CanonicalDesignspace,
        after: CanonicalDesignspace,
    ) {
        self.edit_transaction_history.record_pair(
            "Edit HOI trajectories",
            Checkpoint::Hoi(before),
            Checkpoint::Hoi(after),
        );
    }

    pub(in crate::font) fn replay_hoi_checkpoint(
        &mut self,
        direction: HistoryDirection,
    ) -> Result<HistoryReplayOutcome, HistoryReplayError<String>> {
        match self.replay_checkpoint(Scope::Hoi, direction) {
            Ok(DocumentHistoryReplayOutcome::Empty { .. }) => Ok(HistoryReplayOutcome::Empty),
            Ok(DocumentHistoryReplayOutcome::Changed { .. }) => Ok(HistoryReplayOutcome::Applied),
            Err(_) if self.document_designspace().is_none() => {
                Err(HistoryReplayError::Apply("HOI needs a Designspace".into()))
            }
            Err(DocumentEditTransactionError::StaleDocument) => Err(HistoryReplayError::Stale),
            Err(error) => Err(HistoryReplayError::Apply(error.to_string())),
        }
    }
}
