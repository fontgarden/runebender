// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Shared application history and cache refresh for canonical command and agent edit groups.

use std::collections::BTreeSet;
use std::sync::Arc;

use runebender::font::history::HistoryDirection;
use runebender::font::project::{
    DocumentChange, DocumentEditHistoryReplayOutcome, EditHistoryGroupId,
};

use crate::application::state::workspace::{DocumentGroupScope, HistoryView, Mode, Workspace};
use crate::application::views::modes::glyph_grid::cells_of;

impl Workspace {
    pub(crate) fn record_document_group(
        &mut self,
        group: EditHistoryGroupId,
        change: &DocumentChange,
        scope: DocumentGroupScope,
    ) {
        if scope == DocumentGroupScope::Contextual {
            self.remember_history_view(group, HistoryView::Contextual);
        }
        self.refresh_document_group_change(change);
    }

    /// Refresh only active-source views; switching sources rebuilds other source views canonically.
    /// Refresh the cached glyph entries a document change touched in the active source,
    /// including composites that use a changed glyph, and reload other tabs showing them.
    ///
    /// The grid, rail, previews and text inputs read these entries, so every committed
    /// outline edit must pass through here. The open glyph's own session is left to its
    /// caller. Returns the refreshed glyph names.
    pub(crate) fn refresh_changed_glyphs(&mut self, change: &DocumentChange) -> BTreeSet<String> {
        let active_source = self.font.project.source_id(self.font.active());
        let addresses = change
            .affected_layers()
            .iter()
            .chain(change.dependent_layers());
        let names = addresses
            .filter(|address| Some(address.layer.source) == active_source)
            .filter(|address| {
                self.font.active_layer_address(&address.glyph).as_ref() == Some(*address)
            })
            .map(|address| address.glyph.clone())
            .collect::<BTreeSet<_>>();
        for name in &names {
            if let Some(index) = self.font.index_of(name) {
                self.refresh_glyph_entry(index);
            }
        }
        for tab in &mut self.tabs {
            if tab.session.glyph_name != self.session.glyph_name
                && names.contains(&tab.session.glyph_name)
                && let Some(address) = self.font.active_layer_address(&tab.session.glyph_name)
            {
                Arc::make_mut(&mut tab.session).reload_from_project(&self.font.project, &address);
            }
        }
        names
    }

    /// Re-read one glyph's cached entry and its grid cell after its layer changed.
    ///
    /// The grid and rail cells mirror the entries one to one; refreshing only the changed
    /// one avoids measuring every caption in the font again.
    pub(crate) fn refresh_glyph_entry(&mut self, index: usize) {
        self.font.refresh_entry(index);
        if index < self.cells.len() {
            Arc::make_mut(&mut self.cells)[index] =
                crate::application::views::modes::glyph_grid::cell_of(
                    &self.font,
                    index,
                    &self.palette,
                );
        }
    }

    /// Rebuild every grid cell when the glyph list changed shape; a commit has already
    /// refreshed the cells of the glyphs it touched.
    pub(crate) fn refresh_cells_if_reshaped(&mut self) {
        if self.cells.len() != self.font.glyphs.len() {
            self.cells = Arc::new(cells_of(&self.font, &self.palette));
        }
    }

    fn refresh_document_group_change(&mut self, change: &DocumentChange) {
        let names = self.refresh_changed_glyphs(change);
        for tab in &mut self.tabs {
            if tab.session.glyph_name == self.session.glyph_name
                && names.contains(&tab.session.glyph_name)
                && let Some(address) = self.font.active_layer_address(&tab.session.glyph_name)
            {
                Arc::make_mut(&mut tab.session).reload_from_project(&self.font.project, &address);
            }
        }
        if names.contains(&self.session.glyph_name)
            && let Some(address) = self.font.active_layer_address(&self.session.glyph_name)
        {
            Arc::make_mut(&mut self.session).reload_from_project(&self.font.project, &address);
            if let Some(tab) = self.tabs.get_mut(self.active_tab)
                && tab.session.glyph_name == self.session.glyph_name
            {
                tab.session = self.session.clone();
            }
            self.refresh_metric_bufs();
            self.refresh_coord_bufs();
        }
        self.modified |= self.font.project.is_modified();
    }

    fn remember_history_view(&mut self, group: EditHistoryGroupId, view: HistoryView) {
        let project = &self.font.project;
        self.history_views
            .retain(|id, _| project.document_edit_history_group_state(*id).is_some());
        self.history_views.insert(group, view);
    }

    pub(crate) fn remember_layer_selection(
        &mut self,
        label: &str,
        selection: (
            Option<runebender::font::ComponentId>,
            Option<runebender::font::ComponentId>,
        ),
    ) {
        self.font.project.name_latest_document_history_group(label);
        if let Some(group) = self
            .font
            .project
            .next_document_history_group(HistoryDirection::Undo)
        {
            self.remember_history_view(group, HistoryView::Selection(selection.0, selection.1));
        }
    }

    pub(super) fn next_history_group(&self, redo: bool) -> Option<EditHistoryGroupId> {
        self.font
            .project
            .document_history_groups(direction(redo))
            .find(|group| {
                if !matches!(self.history_views.get(group), Some(HistoryView::Contextual))
                    || matches!(self.mode, Mode::Graph)
                {
                    return true;
                }
                let glyph = match self.mode {
                    Mode::Editor(_) => Some(self.session.glyph_name.as_str()),
                    Mode::Overview | Mode::FontInfo => self
                        .selected
                        .and_then(|index| self.font.glyphs.get(index))
                        .map(|glyph| glyph.name.as_str()),
                    Mode::Graph => None,
                };
                glyph
                    .and_then(|glyph| self.font.active_layer_address(glyph))
                    .is_some_and(|address| {
                        self.font
                            .project
                            .document_history_group_layers(*group)
                            .iter()
                            .any(|target| {
                                target.glyph == address.glyph
                                    && target.layer.source == address.layer.source
                            })
                    })
            })
    }

    #[cfg(test)]
    pub(crate) fn history_step_count(&self, redo: bool) -> usize {
        self.font
            .project
            .document_history_groups(direction(redo))
            .count()
    }

    pub(crate) fn can_editor_history_step(&self, redo: bool) -> bool {
        !self.session.gesture_in_progress()
            && self.next_history_group(redo).is_some_and(|group| {
                self.font
                    .project
                    .check_document_edit_history_group(group, direction(redo))
                    .is_ok()
            })
    }

    pub(crate) fn can_overview_history_step(&self, redo: bool) -> bool {
        self.can_editor_history_step(redo)
    }

    pub(crate) fn undo_open_glyph(&mut self, redo: bool) {
        if matches!(self.mode, Mode::Editor(_)) {
            self.undo_active_edit(redo);
        }
    }

    pub(crate) fn undo_active_edit(&mut self, redo: bool) {
        if matches!(self.mode, Mode::Editor(_)) && self.cancel_interpolation_draft() {
            return;
        }
        let Some(group) = self.next_history_group(redo) else {
            return;
        };
        if matches!(self.mode, Mode::Editor(_)) {
            self.follow_history_into_part(group);
        }
        if let Err(error) = self.replay_document_group(group, direction(redo)) {
            self.note = error;
        }
    }

    /// Targeted and ordinary commands replay the same guarded Project transaction.
    pub(crate) fn replay_document_group(
        &mut self,
        group: EditHistoryGroupId,
        direction: HistoryDirection,
    ) -> Result<DocumentEditHistoryReplayOutcome, String> {
        if self.session.gesture_in_progress() {
            return Err("finish the canvas gesture before history replay".into());
        }
        let redo = direction == HistoryDirection::Redo;
        let result = self
            .font
            .project
            .replay_document_edit_history_group(group, direction)
            .map_err(|error| error.to_string())?;
        if self.font.project.document_history_changes_structure(group) {
            let rename = self
                .font
                .project
                .document_history_renamed_glyph(group)
                .map(|(a, b)| (a.to_owned(), b.to_owned()));
            self.font.rebuild_cache();
            if let Some((old, new)) = rename {
                let (old, new) = if redo { (&old, &new) } else { (&new, &old) };
                self.refresh_renamed_glyph(old, new);
            }
            let project = &self.font.project;
            self.visible_layers.retain(|address| {
                project
                    .document_layer(&address.glyph, &address.layer)
                    .is_some()
            });
            self.refresh_source_views();
        } else {
            self.refresh_document_group_change(&result.change);
            if !result.change.source_metadata().is_empty() {
                self.inspector.features_buf = self.font.feature_text().to_owned();
                self.inspector.features_edited = false;
                let updated = crate::application::controller::session::Metrics::of_canonical(
                    self.font.font_info(),
                );
                Arc::make_mut(&mut self.session).metrics = updated;
                for tab in &mut self.tabs {
                    Arc::make_mut(&mut tab.session).metrics = updated;
                }
                self.sync_font_info_bufs();
                self.refresh_metric_bufs();
            }
            if let Some(HistoryView::Selection(before, after)) = self.history_views.get(&group)
                && self
                    .session
                    .canonical_address()
                    .is_some_and(|address| result.change.affected_layers().contains(address))
            {
                let selected = if redo { *after } else { *before };
                let session = Arc::make_mut(&mut self.session);
                session.selected_component = None;
                if let Some(id) = selected {
                    session.select_component_id(id);
                }
                if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                    tab.session = self.session.clone();
                }
                self.refresh_coord_bufs();
            }
            if result.change.metadata_changed()
                && result
                    .change
                    .affected_layers()
                    .iter()
                    .any(|address| self.session.canonical_address() == Some(address))
            {
                self.inspector.unicode_buf = self
                    .session
                    .codepoint()
                    .map(|value| format!("{:04X}", value as u32))
                    .unwrap_or_default();
            }
        }
        self.modified = true;
        let action = if redo { "Redid" } else { "Undid" };
        self.note = match self.font.project.document_history_renamed_glyph(group) {
            Some((before, after)) => {
                format!("{action} rename to {}", if redo { after } else { before })
            }
            None => format!(
                "{action} {}",
                self.font
                    .project
                    .document_edit_history_group_name(group)
                    .unwrap_or("edit")
            ),
        };
        Ok(result)
    }
}

fn direction(redo: bool) -> HistoryDirection {
    if redo {
        HistoryDirection::Redo
    } else {
        HistoryDirection::Undo
    }
}
