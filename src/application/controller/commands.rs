// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What the menus and shortcuts call. One method is the whole of one user-facing command.

use crate::application::controller::session;
use crate::application::controller::session::{Session, SessionSyncOutcome};
use crate::application::design::theme::Palette;
use crate::application::services::dialogs;
use crate::application::state::workspace::{DocumentGroupScope, Mode, Sort, Tool, Workspace};
use crate::application::views::modes::glyph_grid::cells_of;
use std::sync::Arc;

const SAMPLE_STRINGS: &[&str] = &[
    "HHOHOHOO",
    "nnonoonoo",
    "hamburgefonstiv",
    "HAMBURGEFONSTIV",
    "0123456789",
    "AVATAR Wave Toy Vy",
    "((\"quoted\")) [j] {f}!?",
];

fn suggested_lilufo_filename(family_name: Option<&str>) -> String {
    let stem: String = family_name
        .unwrap_or_default()
        .trim()
        .chars()
        .filter(|character| {
            character.is_ascii_alphanumeric() || matches!(character, ' ' | '-' | '_')
        })
        .collect::<String>()
        .trim()
        .to_owned();
    let stem = if stem.is_empty() {
        "Untitled"
    } else {
        stem.as_str()
    };
    format!("{stem}.lilufo")
}

fn ensure_lilufo_extension(path: std::path::PathBuf) -> std::path::PathBuf {
    if runebender::formats::foreign::ForeignFormat::of(&path)
        == Some(runebender::formats::foreign::ForeignFormat::Lilufo)
    {
        return path;
    }
    let mut name = path.into_os_string();
    name.push(".lilufo");
    std::path::PathBuf::from(name)
}

impl Workspace {
    /// Add the Shapes panel's named base glyph as an undoable component.
    pub(crate) fn command_add_component(&mut self) {
        let base = self.inspector.component_base_buf.trim().to_string();
        let glyph = self.session.glyph_name.clone();
        if self.font.index_of(&glyph).is_none() {
            return;
        }
        let Some(address) = self.font.active_layer_address(&glyph) else {
            self.note = "The active glyph layer is unavailable".into();
            return;
        };
        if base.is_empty()
            || base == glyph
            || self
                .font
                .project
                .document_layer(&base, &address.layer)
                .is_none()
        {
            self.note = format!("Cannot add component {base}");
            return;
        }
        let Ok(mut transaction) = self.font.project.begin_document_layer_transaction(&address)
        else {
            self.note = "The active glyph layer changed before adding the component".into();
            return;
        };
        let Ok(component_id) = transaction
            .draft_mut()
            .add_component(base.clone(), kurbo::Affine::IDENTITY)
        else {
            self.note = format!("Cannot add component {base}");
            return;
        };
        let Ok(runebender::font::project::DocumentEditOutcome::Changed { change, .. }) = self
            .font
            .project
            .commit_document_layer_transaction(transaction)
        else {
            self.note = "The active glyph layer changed before adding the component".into();
            return;
        };
        self.refresh_changed_glyphs(&change);
        self.remember_layer_selection(
            "component add",
            (self.session.selected_component, Some(component_id)),
        );
        if self.reload_canonical_layer(&address) {
            let mut session = (*self.session).clone();
            let _ = session.select_component_id(component_id);
            self.session = Arc::new(session);
            self.refresh_command_coordinates();
            if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                tab.session = self.session.clone();
            }
        }
        self.note = format!("Added component {base}");
    }

    /// Toggle whether the selected component follows its matching anchors.
    pub(crate) fn command_toggle_component_alignment(&mut self) {
        let Some(component_id) = self.session.selected_component else {
            return;
        };
        let glyph = self.session.glyph_name.clone();
        if self.font.index_of(&glyph).is_none() {
            return;
        }
        let Some(address) = self.font.active_layer_address(&glyph) else {
            self.note = "The active glyph layer is unavailable".into();
            return;
        };
        let Ok(mut transaction) = self.font.project.begin_document_layer_transaction(&address)
        else {
            self.note = "The active glyph layer changed before component alignment".into();
            return;
        };
        if !transaction
            .draft()
            .view()
            .components()
            .any(|component| component.id() == component_id)
        {
            return;
        }
        let Ok(disabled) = transaction
            .draft()
            .component_alignment_disabled(component_id)
        else {
            return;
        };
        if transaction
            .draft_mut()
            .set_component_alignment_disabled(component_id, !disabled)
            != Ok(true)
        {
            return;
        }
        if disabled {
            let layer = address.layer.clone();
            let project = &self.font.project;
            if let Err(error) = runebender::font::composites::realign_document_layer(
                transaction.draft_mut(),
                |name| project.document_layer(name, &layer),
                true,
            ) {
                self.note = format!("Cannot align component: {error}");
                return;
            }
        }
        let Ok(runebender::font::project::DocumentEditOutcome::Changed { change, .. }) = self
            .font
            .project
            .commit_document_layer_transaction(transaction)
        else {
            self.note = "The active glyph layer changed before component alignment".into();
            return;
        };
        self.refresh_changed_glyphs(&change);
        self.remember_layer_selection(
            "component alignment",
            (Some(component_id), Some(component_id)),
        );
        let _ = self.reload_canonical_layer(&address);
        let aligned = disabled;
        self.note = if aligned {
            "Component locked to anchors"
        } else {
            "Component unlocked for movement"
        }
        .into();
    }

    /// Realign every anchor-locked component on the open glyph across all masters and inherit
    /// the primary aligned base component's advance width when no local contours are present.
    pub(crate) fn command_realign_all_components(&mut self) {
        let glyph = self.session.glyph_name.clone();
        if self.font.index_of(&glyph).is_none() {
            return;
        }
        let layers: Vec<_> = self
            .font
            .project
            .document_sources()
            .map(|source| source.default_layer())
            .filter(|layer| self.font.project.document_layer(&glyph, layer).is_some())
            .collect();
        let mut transactions = Vec::new();
        {
            let project = &self.font.project;
            for layer in layers {
                let address = runebender::font::variable::GlyphLayerAddress {
                    glyph: glyph.clone(),
                    layer: layer.clone(),
                };
                let Ok(mut tx) = project.begin_document_layer_transaction(&address) else {
                    continue;
                };
                let mut changed = runebender::font::composites::realign_document_layer(
                    tx.draft_mut(),
                    |name| project.document_layer(name, &layer),
                    true,
                )
                .unwrap_or(false);
                // When the composite has no local contours and its primary component is aligned,
                // inherit the base glyph's advance width (matching Glyphs automaticAlignment).
                let inherited_width = {
                    let view = tx.draft().view();
                    let no_contours = view.contours().next().is_none();
                    view.components()
                        .next()
                        .filter(|component| no_contours && !component.alignment_disabled())
                        .and_then(|component| project.document_layer(component.reference(), &layer))
                        .map(|base| base.width())
                };
                if let Some(base_width) = inherited_width
                    && tx.draft_mut().set_width(base_width).unwrap_or(false)
                {
                    changed = true;
                }
                if changed {
                    transactions.push(tx);
                }
            }
        }
        if transactions.is_empty() {
            self.note = "All components are already aligned across masters".into();
            return;
        }
        let masters = transactions.len();
        match self
            .font
            .project
            .commit_document_layer_group("realign all components", transactions)
        {
            Ok(Some((group, change))) => {
                self.record_document_group(group, &change, DocumentGroupScope::Document);
                self.refresh_open_glyph();
                self.note = format!("Realigned components across {masters} master(s)");
            }
            Ok(None) => {}
            Err(error) => {
                self.note = format!("Realign components failed: {error}");
            }
        }
    }

    /// Return `(contour_index, point_index)` when exactly one on-curve point is selected.
    pub(crate) fn selected_on_curve_location(&self) -> Option<(usize, usize)> {
        if self.session.selection.len() != 1 {
            return None;
        }
        let selected_id = *self.session.selection.iter().next()?;
        let layer = self.session.current_layer()?;
        for (ci, contour) in layer.contours().enumerate() {
            for (pi, point) in contour.points().enumerate() {
                if point.id() == selected_id
                    && point.point_type() != runebender::font::LayerPointType::OffCurve
                {
                    return Some((ci, pi));
                }
            }
        }
        None
    }

    /// Attach a Glyphs-style `_corner.*` or `_cap.*` component to the selected on-curve point.
    pub(crate) fn attach_corner_component_to_selected(&mut self, base_name: String) {
        use runebender::font::model::corner_components::CornerComponent;

        let Some((ci, pi)) = self.selected_on_curve_location() else {
            self.note = "Select one on-curve point to attach a corner or cap component".into();
            return;
        };
        let Some(address) = self.session.canonical_address().cloned() else {
            return;
        };
        let result = (|| {
            let mut tx = self
                .font
                .project
                .begin_document_layer_transaction(&address)
                .map_err(|error| error.to_string())?;
            let mut items = tx.draft().view().corner_components();
            items.push(CornerComponent::new(base_name.clone(), ci, pi));
            if !tx.draft_mut().set_corner_components(&items) {
                return Ok(None);
            }
            self.font
                .project
                .commit_document_layer_group("attach corner component", vec![tx])
                .map_err(|error| error.to_string())
        })();
        match result {
            Ok(Some((group, change))) => {
                self.record_document_group(group, &change, DocumentGroupScope::Contextual);
                self.refresh_open_glyph();
                self.note = format!("Attached {base_name} at c{ci} p{pi}");
            }
            Ok(None) => {}
            Err(error) => {
                self.note = format!("Attach corner component failed: {error}");
            }
        }
    }

    /// Toggle horizontal mirroring (`scale.0`) on one attached corner or cap component.
    pub(crate) fn flip_corner_component(&mut self, index: usize) {
        let Some(address) = self.session.canonical_address().cloned() else {
            return;
        };
        let result = (|| {
            let mut tx = self
                .font
                .project
                .begin_document_layer_transaction(&address)
                .map_err(|error| error.to_string())?;
            let mut items = tx.draft().view().corner_components();
            let Some(item) = items.get_mut(index) else {
                return Ok(None);
            };
            item.scale.0 = -item.scale.0;
            if !tx.draft_mut().set_corner_components(&items) {
                return Ok(None);
            }
            self.font
                .project
                .commit_document_layer_group("flip corner component", vec![tx])
                .map_err(|error| error.to_string())
        })();
        match result {
            Ok(Some((group, change))) => {
                self.record_document_group(group, &change, DocumentGroupScope::Contextual);
                self.refresh_open_glyph();
            }
            Ok(None) => {}
            Err(error) => {
                self.note = format!("Flip corner component failed: {error}");
            }
        }
    }

    /// Remove one attached corner or cap component from the active layer.
    pub(crate) fn remove_corner_component(&mut self, index: usize) {
        let Some(address) = self.session.canonical_address().cloned() else {
            return;
        };
        let result = (|| {
            let mut tx = self
                .font
                .project
                .begin_document_layer_transaction(&address)
                .map_err(|error| error.to_string())?;
            let mut items = tx.draft().view().corner_components();
            if index >= items.len() {
                return Ok(None);
            }
            items.remove(index);
            if !tx.draft_mut().set_corner_components(&items) {
                return Ok(None);
            }
            self.font
                .project
                .commit_document_layer_group("remove corner component", vec![tx])
                .map_err(|error| error.to_string())
        })();
        match result {
            Ok(Some((group, change))) => {
                self.record_document_group(group, &change, DocumentGroupScope::Contextual);
                self.refresh_open_glyph();
            }
            Ok(None) => {}
            Err(error) => {
                self.note = format!("Remove corner component failed: {error}");
            }
        }
    }

    /// Bake all attached corner and cap components on the active layer into canonical contours.
    pub(crate) fn command_decompose_corner_components(&mut self) {
        let Some(address) = self.session.canonical_address().cloned() else {
            return;
        };
        let result = (|| {
            let mut tx = self
                .font
                .project
                .begin_document_layer_transaction(&address)
                .map_err(|error| error.to_string())?;
            let layer = address.layer.clone();
            let count = tx
                .draft_mut()
                .decompose_corner_components(|name| self.font.project.document_layer(name, &layer))
                .map_err(|error| error.to_string())?;
            if count == 0 {
                return Ok(None);
            }
            self.font
                .project
                .commit_document_layer_group("decompose corner components", vec![tx])
                .map(|res| res.map(|(g, c)| (g, c, count)))
                .map_err(|error| error.to_string())
        })();
        match result {
            Ok(Some((group, change, count))) => {
                self.record_document_group(group, &change, DocumentGroupScope::Contextual);
                self.refresh_open_glyph();
                self.note = format!("Decomposed {count} corner/cap component(s)");
            }
            Ok(None) => {
                self.note = "No corner or cap components to decompose".into();
            }
            Err(error) => {
                self.note = format!("Decompose corner components failed: {error}");
            }
        }
    }

    /// Add an empty glyph with the first free `glyph(.NNN)` name and open it.
    pub(crate) fn command_new_glyph(&mut self) {
        let mut name = "glyph".to_string();
        let mut counter = 0;
        while self.font.index_of(&name).is_some() {
            counter += 1;
            name = format!("glyph.{counter:03}");
        }
        let upm = self.font.units_per_em();
        if self.font.add_glyph(&name, (upm * 0.5).round(), None) {
            self.cells = Arc::new(cells_of(&self.font, &self.palette));
            self.modified = true;
            self.note = format!("added {name}");
            if let Some(index) = self.font.index_of(&name) {
                self.open_glyph(index);
            }
        }
    }

    /// Duplicate the selected glyph in every master and open the new copy.
    pub(crate) fn command_duplicate_glyph(&mut self) {
        let Some(index) = self.selected else {
            self.note = "select a glyph to duplicate".into();
            return;
        };
        let Some(source) = self.font.glyphs.get(index).map(|glyph| glyph.name.clone()) else {
            return;
        };
        let Some(name) = self.font.duplicate_glyph(&source) else {
            return;
        };
        self.cells = Arc::new(cells_of(&self.font, &self.palette));
        self.modified = true;
        self.note = format!("duplicated {source} as {name}");
        if let Some(index) = self.font.index_of(&name) {
            self.open_glyph(index);
        }
    }

    /// Remove the selected glyph from every master and discard its open tabs.
    pub(crate) fn command_remove_glyph(&mut self) {
        let Some(index) = self.selected else {
            self.note = "select a glyph to remove".into();
            return;
        };
        let Some(name) = self.font.glyphs.get(index).map(|glyph| glyph.name.clone()) else {
            return;
        };
        if !self.font.remove_glyph(&name) {
            return;
        }

        let was_editor = matches!(self.mode, Mode::Editor(_));
        let was_graph = matches!(self.mode, Mode::Graph);
        let removed_active = self.session.glyph_name == name;
        let removed_before = self
            .tabs
            .iter()
            .take(self.active_tab)
            .filter(|tab| tab.session.glyph_name == name)
            .count();
        self.park();
        self.active_tab -= removed_before;
        self.tabs.retain(|tab| tab.session.glyph_name != name);
        self.cells = Arc::new(cells_of(&self.font, &self.palette));
        self.multi_selected = Arc::new(std::collections::HashSet::new());
        self.selected = None;
        self.modified = true;
        self.note = format!("removed {name}");

        if removed_active {
            if !was_editor || self.tabs.is_empty() {
                self.settle_on_overview();
                if was_graph {
                    self.mode = Mode::Graph;
                }
            } else {
                let next = self.active_tab.min(self.tabs.len() - 1);
                self.active_tab = usize::MAX;
                self.activate_tab(next);
            }
        } else if was_editor && let Some(index) = self.font.index_of(&self.session.glyph_name) {
            self.selected = Some(index);
            self.enter_editor_mode(index);
        }
    }

    /// Rebuild the selected glyph in this master from the other masters.
    pub(crate) fn command_reinterpolate(&mut self) {
        let Some(index) = self.selected else {
            return;
        };
        let Some(name) = self.font.glyphs.get(index).map(|glyph| glyph.name.clone()) else {
            return;
        };
        let Some(source) = self.font.project.source_id(self.font.active()) else {
            self.note = "The active source is unavailable".into();
            return;
        };
        let Some(address) = self.font.active_layer_address(&name) else {
            self.note = "The active glyph layer is unavailable".into();
            return;
        };
        let outcome = match self
            .font
            .project
            .reinterpolate_document_layer(&name, source)
        {
            Ok(outcome) => outcome,
            Err(error) => {
                self.note = error;
                return;
            }
        };
        if matches!(
            outcome,
            runebender::font::project::DocumentEditOutcome::Changed { .. }
        ) {
            self.remember_layer_selection(
                "reinterpolate",
                (
                    self.session.selected_component,
                    self.session.selected_component,
                ),
            );
            self.font.rebuild_cache();
            if matches!(self.mode, Mode::Editor(_)) {
                let _ = self.reload_canonical_layer(&address);
                Arc::make_mut(&mut self.session).selection.clear();
                self.refresh_command_coordinates();
            }
            self.cells = Arc::new(cells_of(&self.font, &self.palette));
            self.modified = true;
        }
        self.note = format!("{name}: reinterpolated from the other masters");
    }

    /// Normalize closed-contour winding direction (CCW outers, CW holes) across all masters
    /// for the open glyph in one undoable edit.
    pub(crate) fn command_correct_directions_all_masters(&mut self) {
        let glyph = self.session.glyph_name.clone();
        if self.font.index_of(&glyph).is_none() {
            return;
        }
        let layers: Vec<_> = self
            .font
            .project
            .document_sources()
            .map(|source| source.default_layer())
            .filter(|layer| self.font.project.document_layer(&glyph, layer).is_some())
            .collect();
        let mut transactions = Vec::new();
        let mut reversed_total = 0_usize;
        for layer in layers {
            let address = runebender::font::variable::GlyphLayerAddress {
                glyph: glyph.clone(),
                layer,
            };
            let Ok(mut transaction) = self.font.project.begin_document_layer_transaction(&address)
            else {
                continue;
            };
            match transaction.draft_mut().correct_path_directions() {
                Ok(count) if count > 0 => {
                    reversed_total += count;
                    transactions.push(transaction);
                }
                Ok(_) => {}
                Err(error) => {
                    self.note = format!("Correct directions failed: {error}");
                    return;
                }
            }
        }
        if transactions.is_empty() {
            self.note = "All masters already have canonical path directions".into();
            return;
        }
        let masters_touched = transactions.len();
        match self
            .font
            .project
            .commit_document_layer_group("correct directions across masters", transactions)
        {
            Ok(Some((group, change))) => {
                self.record_document_group(group, &change, DocumentGroupScope::Document);
                self.font.project.recheck_compat(&glyph);
                self.refresh_open_glyph();
                let contour_noun = if reversed_total == 1 {
                    "contour"
                } else {
                    "contours"
                };
                let master_noun = if masters_touched == 1 {
                    "master"
                } else {
                    "masters"
                };
                self.note = format!(
                    "Reversed {reversed_total} {contour_noun} across {masters_touched} {master_noun}"
                );
            }
            Ok(None) => {}
            Err(error) => {
                self.note = format!("Correct directions failed: {error}");
            }
        }
    }

    /// Reorder contours, match closed winding directions, and rotate start points across all
    /// non-active masters to match the active master in one undoable edit.
    pub(crate) fn command_match_contours_to_active_master(&mut self) {
        let glyph = self.session.glyph_name.clone();
        if self.font.index_of(&glyph).is_none() {
            return;
        }
        let Some(active_source) = self.font.project.source_id(self.font.active()) else {
            return;
        };
        let Some(active_layer_id) = self
            .font
            .project
            .document_source(active_source)
            .map(|source| source.default_layer())
        else {
            return;
        };
        let other_layers: Vec<_> = self
            .font
            .project
            .document_sources()
            .filter(|source| source.id() != active_source)
            .map(|source| source.default_layer())
            .filter(|layer| self.font.project.document_layer(&glyph, layer).is_some())
            .collect();
        let mut transactions = Vec::new();
        let mut total_changes = 0_usize;
        {
            let Some(reference) = self.font.project.document_layer(&glyph, &active_layer_id) else {
                return;
            };
            for layer in other_layers {
                let address = runebender::font::variable::GlyphLayerAddress {
                    glyph: glyph.clone(),
                    layer,
                };
                let Ok(mut transaction) =
                    self.font.project.begin_document_layer_transaction(&address)
                else {
                    continue;
                };
                match transaction
                    .draft_mut()
                    .match_contour_structure_to(reference)
                {
                    Ok(count) if count > 0 => {
                        total_changes += count;
                        transactions.push(transaction);
                    }
                    Ok(_) => {}
                    Err(error) => {
                        self.note = format!("Match contours failed: {error}");
                        return;
                    }
                }
            }
        }
        if transactions.is_empty() {
            self.note =
                "Other masters already match the active master's contour order and starts".into();
            return;
        }
        let masters_touched = transactions.len();
        match self
            .font
            .project
            .commit_document_layer_group("match contours to active master", transactions)
        {
            Ok(Some((group, change))) => {
                self.record_document_group(group, &change, DocumentGroupScope::Document);
                self.font.project.recheck_compat(&glyph);
                self.refresh_open_glyph();
                let master_noun = if masters_touched == 1 {
                    "master"
                } else {
                    "masters"
                };
                self.note = format!(
                    "Matched {total_changes} contour alignment(s) across {masters_touched} {master_noun}"
                );
            }
            Ok(None) => {}
            Err(error) => {
                self.note = format!("Match contours failed: {error}");
            }
        }
    }

    /// Harmonize smooth-node handle ratios across all non-active masters to match the active
    /// master, eliminating cross-master interpolation kinks in one undoable edit.
    pub(crate) fn command_fix_interpolation_kinks(&mut self) {
        let glyph = self.session.glyph_name.clone();
        if self.font.index_of(&glyph).is_none() {
            return;
        }
        let Some(active_source) = self.font.project.source_id(self.font.active()) else {
            return;
        };
        let Some(active_layer_id) = self
            .font
            .project
            .document_source(active_source)
            .map(|source| source.default_layer())
        else {
            return;
        };
        let other_layers: Vec<_> = self
            .font
            .project
            .document_sources()
            .filter(|source| source.id() != active_source)
            .map(|source| source.default_layer())
            .filter(|layer| self.font.project.document_layer(&glyph, layer).is_some())
            .collect();
        let mut transactions = Vec::new();
        let mut fixed_total = 0_usize;
        {
            let Some(reference) = self.font.project.document_layer(&glyph, &active_layer_id) else {
                return;
            };
            for layer in other_layers {
                let address = runebender::font::variable::GlyphLayerAddress {
                    glyph: glyph.clone(),
                    layer,
                };
                let Ok(mut transaction) =
                    self.font.project.begin_document_layer_transaction(&address)
                else {
                    continue;
                };
                match transaction
                    .draft_mut()
                    .harmonize_interpolation_kinks(reference)
                {
                    Ok(count) if count > 0 => {
                        fixed_total += count;
                        transactions.push(transaction);
                    }
                    Ok(_) => {}
                    Err(error) => {
                        self.note = format!("Fix interpolation kinks failed: {error}");
                        return;
                    }
                }
            }
        }
        if transactions.is_empty() {
            self.note = "No cross-master interpolation kinks found".into();
            return;
        }
        let masters_touched = transactions.len();
        match self
            .font
            .project
            .commit_document_layer_group("fix interpolation kinks", transactions)
        {
            Ok(Some((group, change))) => {
                self.record_document_group(group, &change, DocumentGroupScope::Document);
                self.refresh_open_glyph();
                let kink_noun = if fixed_total == 1 { "kink" } else { "kinks" };
                let master_noun = if masters_touched == 1 {
                    "master"
                } else {
                    "masters"
                };
                self.note = format!(
                    "Harmonized {fixed_total} interpolation {kink_noun} across {masters_touched} {master_noun}"
                );
            }
            Ok(None) => {}
            Err(error) => {
                self.note = format!("Fix interpolation kinks failed: {error}");
            }
        }
    }

    /// Apply Glyphs-style sidebearing formulas in every master.
    pub(crate) fn command_update_metrics(&mut self) {
        use std::collections::BTreeMap;

        use kurbo::Shape as _;
        use runebender::font::project::{CanonicalLayerTransaction, Project};
        use runebender::font::variable::{GlyphLayerAddress, LayerId};
        use runebender::formats::metadata::metrics_keys::MetricsFormula;

        fn path(
            project: &Project,
            layer: &LayerId,
            drafts: &BTreeMap<String, CanonicalLayerTransaction>,
            name: &str,
        ) -> Option<kurbo::BezPath> {
            let view = |name: &str| {
                drafts
                    .get(name)
                    .map(|transaction| transaction.draft().view())
                    .or_else(|| project.document_layer(name, layer))
            };
            runebender::outline::glyph_paths::canonical_layer_to_bezpath(
                view(name)?,
                view,
                |name| {
                    project
                        .document_glyph(name)
                        .map(|glyph| {
                            glyph
                                .layer_ids()
                                .filter(|id| id.source == layer.source)
                                .filter_map(|id| {
                                    if id == layer {
                                        view(name)
                                    } else {
                                        glyph.layer(id)
                                    }
                                })
                                .collect()
                        })
                        .unwrap_or_default()
                },
            )
            .ok()
        }

        fn resolve_target_glyph<'a>(
            project: &'a Project,
            layer: &LayerId,
            raw: &'a str,
            prefer_left: bool,
        ) -> Option<&'a str> {
            let Some(group) = raw.strip_prefix('@') else {
                return Some(raw);
            };
            let metadata = project.document_font_metadata(layer.source)?;
            let primary = if prefer_left {
                format!("public.kern1.{group}")
            } else {
                format!("public.kern2.{group}")
            };
            let fallback = if prefer_left {
                format!("public.kern2.{group}")
            } else {
                format!("public.kern1.{group}")
            };
            metadata
                .groups()
                .get(&primary)
                .or_else(|| metadata.groups().get(&fallback))
                .and_then(|members| {
                    members
                        .iter()
                        .find(|member| project.document_layer(member, layer).is_some())
                })
                .map(String::as_str)
        }

        fn resolve(
            project: &Project,
            layer: &LayerId,
            drafts: &BTreeMap<String, CanonicalLayerTransaction>,
            formula: &MetricsFormula,
            want_left: bool,
        ) -> Option<f64> {
            match formula {
                MetricsFormula::Constant(value) => Some(*value),
                MetricsFormula::Reference { glyph, mirror, op } => {
                    let read_left = want_left != *mirror;
                    let target = resolve_target_glyph(project, layer, glyph, read_left)?;
                    let ink = path(project, layer, drafts, target)?.bounding_box();
                    let advance = drafts
                        .get(target)
                        .map(|transaction| transaction.draft().view().width())
                        .or_else(|| {
                            project
                                .document_layer(target, layer)
                                .map(|view| view.width())
                        })?;
                    let mut value = if read_left { ink.x0 } else { advance - ink.x1 };
                    if let Some((operator, amount)) = op {
                        value = match operator {
                            '+' => value + amount,
                            '-' => value - amount,
                            '/' if *amount != 0.0 => value / amount,
                            '*' => value * amount,
                            _ => return None,
                        };
                    }
                    Some(value)
                }
            }
        }
        fn resolve_width(
            project: &Project,
            layer: &LayerId,
            drafts: &BTreeMap<String, CanonicalLayerTransaction>,
            formula: &MetricsFormula,
        ) -> Option<f64> {
            match formula {
                MetricsFormula::Constant(value) => Some(*value),
                MetricsFormula::Reference { glyph, op, .. } => {
                    let target = resolve_target_glyph(project, layer, glyph, true)?;
                    let advance = drafts
                        .get(target)
                        .map(|transaction| transaction.draft().view().width())
                        .or_else(|| {
                            project
                                .document_layer(target, layer)
                                .map(|view| view.width())
                        })?;
                    let mut value = advance;
                    if let Some((operator, amount)) = op {
                        value = match operator {
                            '+' => value + amount,
                            '-' => value - amount,
                            '/' if *amount != 0.0 => value / amount,
                            '*' => value * amount,
                            _ => return None,
                        };
                    }
                    Some(value)
                }
            }
        }

        let mut adjusted = 0;
        let staged = (|| {
            let project = &self.font.project;
            let mut staged = Vec::new();
            for source in project.document_sources() {
                let layer = source.default_layer();
                let keyed = project
                    .glyph_names()
                    .filter_map(|name| {
                        let view = project.document_layer(name, &layer)?;
                        let left = view.metrics_formula(true).ok().flatten();
                        let right = view.metrics_formula(false).ok().flatten();
                        let width = view.width_metrics_formula().ok().flatten();
                        (left.is_some() || right.is_some() || width.is_some())
                            .then(|| (name.to_owned(), left, right, width))
                    })
                    .collect::<Vec<_>>();
                let mut drafts = BTreeMap::new();
                for (name, _, _, _) in &keyed {
                    let address = GlyphLayerAddress {
                        glyph: name.clone(),
                        layer: layer.clone(),
                    };
                    drafts.insert(
                        name.clone(),
                        project
                            .begin_document_layer_transaction(&address)
                            .map_err(|error| error.to_string())?,
                    );
                }
                // Resolve chained formulas and components against staged layers, not partially
                // committed root state. All passes and sources publish together below.
                for _ in 0..5 {
                    let mut moved = false;
                    for (name, left, right, width_formula) in &keyed {
                        if let Some(formula) = left
                            && let Some(target) = resolve(project, &layer, &drafts, formula, true)
                            && let Some(outline) = path(project, &layer, &drafts, name)
                        {
                            let delta = (target - outline.bounding_box().x0).round();
                            if delta != 0.0 {
                                let transaction = drafts.get_mut(name).expect("keyed layer draft");
                                let components = transaction
                                    .draft()
                                    .view()
                                    .components()
                                    .map(|component| (component.id(), component.transform()))
                                    .collect::<Vec<_>>();
                                let draft = transaction.draft_mut();
                                let mut changed = draft
                                    .transform_points(&[], kurbo::Affine::translate((delta, 0.0)))
                                    .map_err(|error| error.to_string())?;
                                for (id, transform) in components {
                                    changed |= draft
                                        .set_component_transform(
                                            id,
                                            kurbo::Affine::translate((delta, 0.0)) * transform,
                                        )
                                        .map_err(|error| error.to_string())?;
                                }
                                if changed {
                                    moved = true;
                                    adjusted += 1;
                                }
                            }
                        }
                        if let Some(formula) = width_formula
                            && let Some(target) = resolve_width(project, &layer, &drafts, formula)
                        {
                            let wanted = target.round();
                            let transaction = drafts.get_mut(name).expect("keyed layer draft");
                            if (transaction.draft().view().width() - wanted).abs() >= 1.0
                                && transaction
                                    .draft_mut()
                                    .set_width(wanted)
                                    .map_err(|error| error.to_string())?
                            {
                                moved = true;
                                adjusted += 1;
                            }
                        }
                        if let Some(formula) = right
                            && let Some(target) = resolve(project, &layer, &drafts, formula, false)
                            && let Some(outline) = path(project, &layer, &drafts, name)
                        {
                            let wanted = (outline.bounding_box().x1 + target).round();
                            let transaction = drafts.get_mut(name).expect("keyed layer draft");
                            if (transaction.draft().view().width() - wanted).abs() >= 1.0
                                && transaction
                                    .draft_mut()
                                    .set_width(wanted)
                                    .map_err(|error| error.to_string())?
                            {
                                moved = true;
                                adjusted += 1;
                            }
                        }
                    }
                    if !moved {
                        break;
                    }
                }
                staged.extend(drafts.into_values());
            }
            Ok::<_, String>(staged)
        })();
        let result = staged.and_then(|transactions| {
            self.font
                .project
                .commit_document_layer_group("update metrics", transactions)
                .map_err(|error| error.to_string())
        });
        match result {
            Ok(Some((group, change))) => {
                self.record_document_group(group, &change, DocumentGroupScope::Document);
                self.note = format!("Metrics keys: {adjusted} sidebearings adjusted");
            }
            Ok(None) => self.note = "Metrics keys: everything in sync".into(),
            Err(error) => self.note = format!("Metrics keys: {error}"),
        }
    }

    /// Select positional Arabic forms whose joining bands disagree.
    pub(crate) fn command_check_joining(&mut self) {
        use runebender::analysis::measure::joining_band;

        let mut bands = Vec::new();
        let mut broken = Vec::new();
        for (index, entry) in self.font.glyphs.iter().enumerate() {
            let (joins_left, joins_right) = if entry.name.ends_with(".init") {
                (true, false)
            } else if entry.name.ends_with(".medi") {
                (true, true)
            } else if entry.name.ends_with(".fina") {
                (false, true)
            } else {
                continue;
            };
            for left in [true, false] {
                if (left && joins_left) || (!left && joins_right) {
                    match joining_band(&entry.outline, entry.advance, left, 2.0) {
                        Some((lo, hi)) => bands.push((index, lo, hi)),
                        None => broken.push(index),
                    }
                }
            }
        }
        if bands.is_empty() && broken.is_empty() {
            self.note = "Joining: no positional forms to check".into();
            return;
        }
        if bands.is_empty() {
            // Every positional form is empty, so there is no band to compare against.
            let count = broken.len();
            self.multi_selected = Arc::new(broken.into_iter().collect());
            self.selected = None;
            self.note = format!("Joining: {count} form(s) have no joining stroke (selected)");
            return;
        }
        let median = |mut values: Vec<f64>| {
            values.sort_by(f64::total_cmp);
            values[values.len() / 2]
        };
        let med_lo = median(bands.iter().map(|(_, lo, _)| *lo).collect());
        let med_hi = median(bands.iter().map(|(_, _, hi)| *hi).collect());
        let mut off: std::collections::HashSet<usize> = bands
            .into_iter()
            .filter(|(_, lo, hi)| (lo - med_lo).abs() > 4.0 || (hi - med_hi).abs() > 4.0)
            .map(|(index, _, _)| index)
            .collect();
        off.extend(broken);
        let count = off.len();
        self.multi_selected = Arc::new(off);
        self.selected = None;
        self.note = if count == 0 {
            format!("Joining: all forms share the {med_lo:.0}–{med_hi:.0} band")
        } else {
            format!("Joining: {count} form(s) off the {med_lo:.0}–{med_hi:.0} band (selected)")
        };
    }

    /// Derive selected composable glyphs, or every recipe when none are selected.
    pub(crate) fn command_compose_from_anchors(&mut self) {
        let names: Vec<String> = self
            .multi_selected
            .iter()
            .filter_map(|index| self.font.glyphs.get(*index))
            .map(|glyph| glyph.name.clone())
            .collect();
        let only = (!names.is_empty()).then_some(names);
        let Some(source) = self.font.project.source_id(self.font.active()) else {
            self.note = "Compose: the active source is unavailable".into();
            return;
        };
        let plan = match runebender::font::compose::plan_project(
            &self.font.project,
            source,
            only.as_deref(),
        ) {
            Ok(plan) => plan,
            Err(error) => {
                self.note = format!("Compose: {error}");
                return;
            }
        };
        let report = if plan.replacements.is_empty() {
            plan.report
        } else {
            match runebender::font::proposal::write_composition_project(
                &mut self.font.project,
                source,
                plan,
            ) {
                Ok(report) => report,
                Err(error) => {
                    self.note = format!("Compose: {error}");
                    return;
                }
            }
        };
        let proposed = report.proposed().len();
        let current = report
            .derived
            .iter()
            .filter(|derived| derived.up_to_date)
            .count();
        self.modified |= report.proposal.is_some();
        self.note = format!("Compose: {proposed} proposed, {current} up to date");
        if !report.skipped.is_empty() {
            self.note
                .push_str(&format!(", {} skipped", report.skipped.len()));
        }
        self.refresh_proposals();
    }

    /// Make mask subtraction permanent in every master.
    pub(crate) fn command_bake_masks(&mut self) {
        let Some(index) = self.selected else {
            return;
        };
        let Some(name) = self.font.glyphs.get(index).map(|glyph| glyph.name.clone()) else {
            return;
        };
        let staged = (|| {
            let mut transactions = Vec::new();
            for source in self.font.project.document_sources() {
                let address = runebender::font::variable::GlyphLayerAddress {
                    glyph: name.clone(),
                    layer: source.default_layer(),
                };
                if self
                    .font
                    .project
                    .document_layer(&name, &address.layer)
                    .is_none()
                {
                    continue;
                }
                let mut transaction = self
                    .font
                    .project
                    .begin_document_layer_transaction(&address)
                    .map_err(|error| error.to_string())?;
                if transaction
                    .draft_mut()
                    .bake_masks()
                    .map_err(|error| error.to_string())?
                {
                    transactions.push(transaction);
                }
            }
            Ok::<_, String>(transactions)
        })();
        let result = staged.and_then(|transactions| {
            self.font
                .project
                .commit_document_layer_group("bake masks", transactions)
                .map_err(|error| error.to_string())
        });
        match result {
            Ok(Some((group, change))) => {
                let baked = change.affected_layers().len();
                self.font.project.compute_compat();
                self.record_document_group(group, &change, DocumentGroupScope::Document);
                self.note = format!("Masks baked in {baked} master(s)");
            }
            Ok(None) => self.note = "No masks to bake".into(),
            Err(error) => self.note = format!("Masks: {error}"),
        }
    }

    /// Write the selected glyph as SVG beside the document source.
    pub(crate) fn command_export_glyph_svg(&mut self) {
        let Some(index) = self.selected else {
            return;
        };
        let Some(entry) = self.font.glyphs.get(index) else {
            return;
        };
        let svg = runebender::formats::svg::glyph_svg(
            &entry.outline,
            entry.advance,
            self.font.ascender(),
            self.font.descender(),
        );
        let directory = self
            .font
            .document_source()
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."));
        let output = directory.join(format!("{}.svg", entry.name));
        self.note = match std::fs::write(&output, svg) {
            Ok(()) => format!("wrote {}", output.display()),
            Err(error) => format!("SVG export failed: {error}"),
        };
    }

    /// Sync open session and tab metrics plus inspector drafts after a live font-info update.
    pub(crate) fn sync_live_font_info_metrics(&mut self) {
        let updated = session::Metrics::of_canonical(self.font.font_info());
        Arc::make_mut(&mut self.session).metrics = updated;
        for tab in &mut self.tabs {
            Arc::make_mut(&mut tab.session).metrics = updated;
        }
        self.sync_font_info_bufs();
    }

    /// Whether Save As defaults to a `.lilufo` package for this workspace.
    pub(crate) fn prefers_lilufo_save(&self) -> bool {
        self.dropped_specimen.is_some()
            || self.font.project.foreign_source().is_some_and(|source| {
                source.format == runebender::formats::foreign::ForeignFormat::Lilufo
            })
            || (self.untitled && self.standard.spec().prefer_lilufo_save)
    }

    /// Switch the workspace's active design standard, updating editor grid spacing and (when on
    /// an untitled empty template) its metrics and placeholder widths.
    pub(crate) fn set_design_standard(
        &mut self,
        standard: runebender::font::standard::DesignStandard,
    ) {
        self.standard = standard;
        let spacing = standard.spec().grid.editor_grid_spacing;
        Arc::make_mut(&mut self.session).grid_spacing = spacing;
        for tab in &mut self.tabs {
            Arc::make_mut(&mut tab.session).grid_spacing = spacing;
        }
        if self.untitled {
            let was_modified = self.modified;
            match self.font.project.apply_standard_to_empty_template(standard) {
                Ok(true) => {
                    if !was_modified {
                        self.font.project.mark_saved();
                    }
                    self.font.rebuild_cache();
                    self.cells = Arc::new(cells_of(&self.font, &self.palette));
                    self.sync_font_info_bufs();
                }
                Ok(false) => {}
                Err(error) => {
                    self.note = format!("Design standard update failed: {error}");
                    return;
                }
            }
        }
        self.note = crate::application::state::workspace::standard_status_note(standard);
    }

    /// Pick a destination directory (or `.lilufo` package for specimen-bootstrapped, Font.Garden
    /// untitled, and `.lilufo` fonts) and keep saving each master there.
    pub(crate) fn command_save_as(&mut self) -> bool {
        let start = if self.untitled {
            std::env::var_os("HOME").map(std::path::PathBuf::from)
        } else {
            self.font
                .document_source()
                .parent()
                .map(std::path::Path::to_path_buf)
        };
        let start_dir = start.as_deref().unwrap_or(std::path::Path::new("."));
        let destination = if self.prefers_lilufo_save() {
            let suggested =
                suggested_lilufo_filename(self.font.font_info().names.family_name.as_deref());
            dialogs::save_lilufo(start_dir, &suggested).map(ensure_lilufo_extension)
        } else {
            dialogs::folder(start_dir)
        };
        self.save_as_selected(destination.as_deref())
    }

    /// Resolve the folder picker without losing edits when it is cancelled or writing fails.
    pub(crate) fn save_as_selected(&mut self, directory: Option<&std::path::Path>) -> bool {
        let Some(directory) = directory else {
            return false;
        };
        self.request_save_as(directory)
    }

    /// Copy this document into a new directory and make that copy current.
    pub(crate) fn save_as_to(&mut self, directory: &std::path::Path) -> bool {
        if self.inspector.features_edited {
            self.note = "Apply or Revert feature edits before saving".into();
            return false;
        }
        if let Err(error) = self.font.project.save_as(directory) {
            self.note = format!("Save As refused: {error}");
            return false;
        }
        self.prepare_save_as();
        self.modified = false;
        let source = self.font.source();
        let label = source
            .file_name()
            .map(|name| name.to_string_lossy())
            .unwrap_or_else(|| source.as_os_str().to_string_lossy());
        self.note = format!("Saved {label}");
        true
    }

    /// Pick and open a nodes graph.
    pub(crate) fn command_open_graph(&mut self) {
        let start = self
            .font
            .document_source()
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."));
        if let Some(path) = dialogs::nodes(start) {
            self.open_graph_file(&path);
        }
    }

    /// Trace the placed picture where it sits, or pick a raster image and add its trace.
    pub(crate) fn command_trace_image(&mut self) {
        self.command_trace_image_with_mode(
            runebender::formats::image_trace::TraceModeChoice::Default,
        );
    }

    /// Trace the placed picture or a chosen raster image using an explicit `img2bez` curve mode.
    pub(crate) fn command_trace_image_with_mode(
        &mut self,
        mode: runebender::formats::image_trace::TraceModeChoice,
    ) {
        if !matches!(self.mode, Mode::Editor(_)) {
            return;
        }
        // A placed picture is traced where it sits; without one, pick a file to trace.
        if self.session.has_image() {
            self.command_trace_placed_image_with_mode(false, mode);
            return;
        }
        let start = self
            .font
            .document_source()
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."));
        let Some(path) = dialogs::image(start) else {
            return;
        };
        let traced = runebender::formats::image_trace::trace_image_file(
            &path,
            &runebender::formats::image_trace::TraceConfig {
                target_height: (self.font.ascender() - self.font.descender()).max(1.0),
                y_offset: self.font.descender(),
                advance: self.session.advance().max(1.0),
                mode,
                ..Default::default()
            },
        );
        match traced {
            Ok(glyph) => {
                let count = glyph.len();
                self.apply_op(move |session| session.append_imported_contours(glyph));
                self.note = format!("Traced {count} contour(s) ({})", mode.name());
            }
            Err(error) => self.note = format!("Trace: {error}"),
        }
    }

    /// Pick an SVG and append its contours to the open glyph.
    pub(crate) fn command_import_svg(&mut self) {
        if !matches!(self.mode, Mode::Editor(_)) {
            return;
        }
        let start = self
            .font
            .document_source()
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."));
        let Some(path) = dialogs::svg(start) else {
            return;
        };
        let contours = std::fs::read_to_string(path)
            .map_err(|error| error.to_string())
            .and_then(|svg| {
                runebender::formats::svg::svg_to_contours(
                    &svg,
                    self.font.ascender(),
                    self.font.descender(),
                )
            });
        match contours {
            Ok(contours) => {
                let count = contours.len();
                self.apply_op(move |session| session.append_imported_contours(contours));
                self.note = format!("Imported {count} SVG contour(s)");
            }
            Err(error) => self.note = format!("SVG import: {error}"),
        }
    }

    /// Pick a local model and run its structure-preserving bolden task.
    pub(crate) fn command_bolden_with_model(&mut self) {
        let Mode::Editor(index) = self.mode else {
            return;
        };
        let start = Self::models_dir().unwrap_or_else(|| {
            self.font
                .document_source()
                .parent()
                .unwrap_or_else(|| std::path::Path::new("."))
                .to_path_buf()
        });
        let Some(directory) = dialogs::folder(&start) else {
            return;
        };
        self.load_model(&directory);
        if self.ai_tools.ai.dir.as_deref() == Some(directory.as_path()) {
            self.run_task("bolden", Some(index));
        }
    }

    /// Unlink the open glyph's background image, preserving the stored file.
    pub(crate) fn command_remove_image(&mut self) {
        if !matches!(self.mode, Mode::Editor(_)) || !self.session.has_image() {
            return;
        }
        if self.session.image_locked() {
            self.note = "The image is locked; unlock it to remove it".into();
            return;
        }
        self.apply_op(|session| session.remove_image());
        self.note = "Removed image".into();
    }

    pub(crate) fn new_glyph(&mut self) {
        let name = self.filters.filter.trim().to_string();
        let upm = self.font.units_per_em();
        if self.font.add_glyph(&name, (upm * 0.5).round(), None) {
            self.cells = Arc::new(cells_of(&self.font, &self.palette));
            self.filters.filter.clear();
            if let Some(i) = self.font.index_of(&name) {
                self.open_glyph(i);
            }
            self.modified = true;
        }
    }

    /// Generate the chosen coverage targets across all masters as one undoable edit.
    pub(crate) fn generate_missing(
        &mut self,
        set: &runebender::ui::sidebar::CharacterFilter,
        selected: Option<&std::collections::HashSet<String>>,
    ) {
        let mut wanted = self.missing_filter_targets(set);
        if let Some(selected) = selected {
            wanted.retain(|(name, _)| selected.contains(name));
        }
        if wanted.is_empty() {
            return;
        }
        let before = self.cells.clone();
        let added = match self.font.add_missing(&wanted) {
            Ok(added) => added,
            Err(error) => {
                tracing::warn!(%error, "Could not generate missing glyphs");
                self.note = error;
                return;
            }
        };
        self.filters.missing_review = None;
        let remap = |index: usize| {
            before
                .get(index)
                .and_then(|cell| self.font.index_of(&cell.name))
        };
        if added > 0 {
            self.selected = self.selected.and_then(remap);
            self.multi_selected = Arc::new(
                self.multi_selected
                    .iter()
                    .copied()
                    .filter_map(remap)
                    .collect(),
            );
            if let Mode::Editor(old_index) = self.mode
                && let Some(index) = remap(old_index)
            {
                self.mode = Mode::Editor(index);
            }
            self.cells = Arc::new(cells_of(&self.font, &self.palette));
            self.modified = true;
        }
        self.note = match added {
            0 => "nothing missing".into(),
            1 => "added 1 glyph".into(),
            n => format!("added {n} glyphs"),
        };
    }

    /// Advance to the next theme, reloading the palette and the baked cell
    /// colors. Exercises the design-token kernel: one id swaps every role.
    pub(crate) fn cycle_theme(&mut self) {
        let ids = crate::application::services::themes::catalog().ids();
        let i = ids.iter().position(|id| id == self.palette.id).unwrap_or(0);
        self.set_theme(&ids[(i + 1) % ids.len()]);
    }

    /// Apply an installed theme and rebuild glyph cells with its mark palette.
    pub(crate) fn set_theme(&mut self, id: &'static str) {
        self.set_palette(Arc::new(Palette::load(id)));
    }

    /// Carry a resolved palette to a workspace and color its current glyph cells.
    pub(crate) fn set_palette(&mut self, palette: Arc<Palette>) {
        self.cells = Arc::new(cells_of(&self.font, &palette));
        self.palette = palette;
    }

    pub(crate) fn command_expand_stroke(&mut self) {
        if self.interp_preview().is_some() {
            return;
        }
        let style = runebender::font::model::contour_strokes::parse_stroke_input(
            &self.inspector.stroke_buf,
        )
        .or_else(|| {
            let default_stroke = self.font.project.document_default_stroke();
            self.session
                .current_layer()?
                .contour_strokes()
                .into_iter()
                .find_map(|item| item.resolve(default_stroke.as_ref()))
        });
        if let Some(style) = style {
            self.apply_op(|session| session.expand_stroke_styled(&style));
        }
    }

    pub(crate) fn command_set_live_stroke(&mut self) {
        if self.interp_preview().is_some() {
            return;
        }
        let style = runebender::font::model::contour_strokes::parse_stroke_input(
            &self.inspector.stroke_buf,
        )
        .or_else(|| {
            self.font
                .project
                .document_default_stroke()
                .map(|spec| spec.to_stroke_style())
        })
        .unwrap_or_else(|| runebender::outline::effects::StrokeStyle::monoline(72.0));
        self.apply_op(|session| session.set_live_stroke(&style));
    }

    pub(crate) fn command_clear_live_stroke(&mut self) {
        if self.interp_preview().is_some() {
            return;
        }
        self.apply_op(Session::clear_live_stroke);
    }

    pub(crate) fn command_filter_offset(&mut self) {
        if let Ok(delta) = self.inspector.offset_buf.trim().parse::<f64>() {
            self.apply_op(|session| session.offset(delta));
        }
    }

    pub(crate) fn command_filter_extrude(&mut self) {
        let text = self.inspector.extrude_buf.trim();
        let keep_front = text.starts_with(['k', 'K']);
        let mut parts = text
            .trim_start_matches(['k', 'K'])
            .trim()
            .split(',')
            .map(str::trim);
        let Some(offset) = parts.next().and_then(|value| value.parse::<f64>().ok()) else {
            return;
        };
        let angle = parts
            .next()
            .and_then(|value| value.parse::<f64>().ok())
            .unwrap_or(30.0);
        self.apply_op(|session| session.extrude(offset, angle, keep_front));
    }

    pub(crate) fn command_filter_roughen(&mut self) {
        let mut parts = self.inspector.roughen_buf.trim().split(',').map(str::trim);
        let Some(segment) = parts.next().and_then(|value| value.parse::<f64>().ok()) else {
            return;
        };
        let horizontal = parts
            .next()
            .and_then(|value| value.parse::<f64>().ok())
            .unwrap_or(segment);
        let vertical = parts
            .next()
            .and_then(|value| value.parse::<f64>().ok())
            .unwrap_or(segment / 2.0);
        self.inspector.roughen_seed = self.inspector.roughen_seed.wrapping_add(1);
        let seed = self.inspector.roughen_seed;
        self.apply_op(|session| session.roughen(segment, horizontal, vertical, seed));
    }

    pub(crate) fn command_filter_slant(&mut self) {
        if let Ok(degrees) = self.inspector.slant_buf.trim().parse::<f64>()
            && degrees != 0.0
            && degrees.abs() < 89.0
        {
            self.apply_op(|session| {
                session.transform(kurbo::Affine::skew(degrees.to_radians().tan(), 0.0))
            });
        }
    }

    pub(crate) fn dispatch(&mut self, action: crate::application::command::AppAction) {
        let previous_message = self.note.clone();
        let revision = self.font.project.document_revision();
        self.dispatch_inner(action);
        self.record_ui_action(
            "menu_or_shortcut",
            format!("{action:?}"),
            &previous_message,
            revision,
        );
    }

    fn dispatch_inner(&mut self, action: crate::application::command::AppAction) {
        if !super::features::graph::VIEW_ENABLED && action.requires_graph_view() {
            return;
        }
        if self.interpolation_is_active() && matches!(self.mode, Mode::Editor(_)) {
            use super::features::interpolation::{InterpolationEvent, command_allowed};
            if !command_allowed(action) {
                self.note = "Leave interpolation mode to edit a source drawing".into();
                return;
            }
            let selection = match action {
                crate::application::command::AppAction::SelectAll => {
                    Some(InterpolationEvent::SelectAll)
                }
                crate::application::command::AppAction::DeselectAll => {
                    Some(InterpolationEvent::Select(Vec::new()))
                }
                crate::application::command::AppAction::InvertSelection => {
                    self.interpolation_canvas().ok().map(|canvas| {
                        InterpolationEvent::Select(
                            (0..canvas.connections.len())
                                .filter(|index| !canvas.selected.contains(index))
                                .collect(),
                        )
                    })
                }
                _ => None,
            };
            if let Some(event) = selection {
                self.interpolation_event(event);
                return;
            }
        }
        #[cfg(target_arch = "wasm32")]
        if let Some(note) = crate::application::browser::intercept(action, self.modified) {
            self.note = note;
            return;
        }
        use crate::application::command::AppAction as A;
        if matches!(self.mode, Mode::Editor(_))
            && !self.on_active_master()
            && matches!(action, A::SelectAll | A::InvertSelection)
        {
            return;
        }
        match action {
            A::CommandPalette => unreachable!("The window opens the command palette"),
            A::Quit => unreachable!("Quit is handled at the application shell"),
            A::Save => {
                // On the nodes canvas, Save writes the graph file too.
                if matches!(self.mode, Mode::Graph) {
                    self.save_graph_file();
                }
                self.request_save();
            }
            A::OpenFont | A::OpenFontFolder => unreachable!("Open belongs to AppState"),
            A::SaveAs => {
                self.command_save_as();
            }
            A::RevertToSaved => {
                if dialogs::confirm_revert() {
                    self.revert_to_saved();
                }
            }
            A::ExportFont => self.command_export(),
            A::ConnectAiClients => self.connect_ai_clients(),
            #[cfg(target_arch = "wasm32")]
            A::ExportWoff2 => self.command_export_woff2(),
            #[cfg(target_arch = "wasm32")]
            A::DownloadSources => unreachable!("source downloads are handled by the browser host"),
            A::Undo if self.preview.proof_view && self.review.pencil => {
                let prefix = crate::application::widgets::proof_pencil::prefix(self);
                self.review.annotations.lock().unwrap().undo(&prefix);
            }
            A::Redo if self.preview.proof_view && self.review.pencil => {}
            // In the graph, Undo and Redo step the graph's own history first.
            A::Undo
                if matches!(self.mode, Mode::Graph)
                    && super::features::graph::controls::live_graph_step(self, false) => {}
            A::Redo
                if matches!(self.mode, Mode::Graph)
                    && super::features::graph::controls::live_graph_step(self, true) => {}
            A::Undo => self.undo_active_edit(false),
            A::Redo => self.undo_active_edit(true),
            A::Overview => {
                if matches!(self.mode, Mode::Editor(_) | Mode::FontInfo | Mode::Graph) {
                    self.back_to_overview();
                }
            }
            A::FontInfo => self.open_font_info(),
            A::BeginSpacePan => self.begin_space_pan(),
            A::EndSpacePan => self.end_space_pan(),
            A::Tool(t) => self.select_tool(t),
            A::FlipHorizontal => self.apply_op(|s| s.flip_horizontal()),
            A::FlipVertical => self.apply_op(|s| s.flip_vertical()),
            A::Rotate90 => self.apply_op(|s| s.rotate_90()),
            A::RotateRight => self.apply_op(|s| s.rotate_90_clockwise()),
            A::Rotate180 => self.apply_op(|s| s.transform(kurbo::Affine::scale(-1.0))),
            A::RemoveOverlap => self.apply_op(|s| s.remove_overlap()),
            A::BooleanUnion => self.apply_op(|s| s.boolean(session::BoolOp::Union)),
            A::BooleanSubtract => self.apply_op(|s| s.boolean(session::BoolOp::Subtract)),
            A::BooleanIntersect => self.apply_op(|s| s.boolean(session::BoolOp::Intersect)),
            A::BooleanExclude => self.apply_op(|s| s.boolean(session::BoolOp::Exclude)),
            A::Decompose => self.apply_op(|s| s.decompose()),
            A::Duplicate => self.apply_op(|s| s.duplicate()),
            A::DuplicateRepeat => self.apply_op(|s| s.duplicate_repeat()),
            A::ReverseContours => self.apply_op(|s| s.reverse()),
            A::SetStartPoint => self.apply_op(|s| s.set_start()),
            A::TidyPaths => self.apply_op(|s| s.tidy_paths()),
            A::AddExtremes => self.apply_op(|s| s.add_extremes()),
            A::RoundCoordinates => self.apply_op(|s| s.round_coordinates()),
            A::CorrectPathDirection => self.apply_op(|s| s.correct_path_direction()),
            A::MetaballsToCubic => self.edit_metaballs(|s| s.collapse_metaballs(false)),
            A::MetaballsToHyperbezier => {
                self.edit_metaballs(|s| s.collapse_metaballs_to_hyperbezier());
            }
            A::FontMetaballsToCubic => self.collapse_font_metaballs(),
            A::HyperToCubic => self.apply_op(|s| s.hyper_to_cubic()),
            A::QuadsToCubics => self.apply_op(|s| s.quads_to_cubics()),
            A::CubicsToQuads => self.apply_op(|s| s.cubics_to_quads()),
            A::RoundCorners => self.apply_op(|s| s.round_corners()),
            A::Harmonize => self.apply_op(|s| s.harmonize()),
            A::Balance => self.apply_op(|s| s.balance()),
            A::Optimize => self.apply_op(|s| s.optimize()),
            A::FilterOffset => self.command_filter_offset(),
            A::FilterExtrude => self.command_filter_extrude(),
            A::FilterRoughen => self.command_filter_roughen(),
            A::FilterSlant => self.command_filter_slant(),
            A::NewFont => self.new_font(),
            A::Standard(_) => {
                unreachable!("design standard switching is handled at the application shell")
            }
            A::CycleTheme => self.cycle_theme(),
            A::ToggleTranslucency => {
                unreachable!("window translucency is handled at the application shell")
            }
            A::Theme(id) => self.set_theme(id),
            A::ZoomToFit => {
                let mut session = (*self.session).clone();
                session.fitted = false;
                self.session = Arc::new(session);
            }
            A::ShowAllMasters => {
                self.show_all_masters = !self.show_all_masters;
                self.reference_layers.clear();
                if self.show_all_masters {
                    self.reference_layers.extend(
                        (0..self.font.master_count()).filter(|index| *index != self.font.active()),
                    );
                }
                self.note = if self.show_all_masters {
                    "showing all masters".into()
                } else {
                    "showing selected reference masters".into()
                };
            }
            A::NextMaster | A::PreviousMaster => {
                let count = self.font.master_count();
                if count > 1 {
                    let current = self.font.active();
                    let next = if matches!(action, A::NextMaster) {
                        (current + 1) % count
                    } else {
                        (current + count - 1) % count
                    };
                    self.set_master(next);
                }
            }
            A::SelectMaster(index) => {
                if index < self.font.master_count() {
                    self.set_master(index);
                }
            }
            A::NextSampleString | A::PreviousSampleString => {
                let count = SAMPLE_STRINGS.len();
                self.sample_index = if matches!(action, A::NextSampleString) {
                    (self.sample_index + 1) % count
                } else {
                    (self.sample_index + count - 1) % count
                };
                self.preview.preview_text = SAMPLE_STRINGS[self.sample_index].into();
                self.note = format!("Sample: {}", self.preview.preview_text);
            }
            A::JoiningContexts => self.show_joining_contexts(),
            A::NextDraft => self.step_draft(true),
            A::PreviousDraft => self.step_draft(false),
            A::GradeRed => self.grade_draft("red"),
            A::GradeOrange => self.grade_draft("orange"),
            A::GradeYellow => self.grade_draft("yellow"),
            A::GradeGreen => self.grade_draft("green"),
            A::AcceptReviewProposal => self.apply_review_glyph(),
            A::RejectReviewProposal => self.reject_review_proposal(),
            A::NextReviewProposal => self.next_review_proposal(),
            A::MeasureColorize => self.view.colorize = !self.view.colorize,
            A::MeasureHandles => self.view.handles = !self.view.handles,
            A::MeasureSegments => self.view.segments = !self.view.segments,
            A::MeasureSizes => self.view.sizes = !self.view.sizes,
            A::MeasureSpans => self.view.spans = !self.view.spans,
            A::GridDots => self.view.grid_lines = false,
            A::GridLines => self.view.grid_lines = true,
            A::MeasureSideBearings => self.view.bearings = !self.view.bearings,
            A::MeasurePopcount => self.view.popcount = !self.view.popcount,
            A::MeasureAllOn => {
                self.view.colorize = true;
                self.view.handles = true;
                self.view.segments = true;
                self.view.sizes = true;
                self.view.spans = true;
                self.view.bearings = true;
            }
            A::MeasureAllOff => {
                self.view.colorize = false;
                self.view.handles = false;
                self.view.segments = false;
                self.view.sizes = false;
                self.view.spans = false;
                self.view.bearings = false;
            }
            A::GenerateMissing => match self.selected_coverage_filter() {
                Some(set) => self.generate_missing(set, None),
                None => self.note = "select a coverage filter in the sidebar first".into(),
            },
            A::NewGlyph => self.command_new_glyph(),
            A::DuplicateGlyph => self.command_duplicate_glyph(),
            A::RemoveGlyph => self.command_remove_glyph(),
            A::UpdateMetrics => self.command_update_metrics(),
            A::Reinterpolate => self.command_reinterpolate(),
            A::CheckJoining => self.command_check_joining(),
            A::ComposeFromAnchors => self.command_compose_from_anchors(),
            A::BakeMasks => self.command_bake_masks(),
            A::ExportGlyphSvg => self.command_export_glyph_svg(),
            A::TraceImage => self.command_trace_image(),
            A::TraceImageSmooth => self.command_trace_image_with_mode(
                runebender::formats::image_trace::TraceModeChoice::Organic,
            ),
            A::TraceImageSmoothG2 => self.command_trace_image_with_mode(
                runebender::formats::image_trace::TraceModeChoice::SmoothG2,
            ),
            A::TraceImageLine => self.command_trace_image_with_mode(
                runebender::formats::image_trace::TraceModeChoice::LineOnly,
            ),
            A::BoldenWithModel => self.command_bolden_with_model(),
            A::PlaceImage => self.command_place_image(),
            A::ImportSvg => self.command_import_svg(),
            A::RemoveImage => self.command_remove_image(),
            A::SortByName => self.filters.sort = Sort::Name,
            A::SortByUnicode => self.filters.sort = Sort::Unicode,
            A::GraphTab => self.enter_graph_mode(),
            A::GraphNew => self.new_graph_file(),
            A::GraphOpen => self.command_open_graph(),
            A::GraphSave => self.save_graph_file(),
            A::GraphRun => {
                if self.graph.live_selected {
                    super::features::graph::controls::run_live_comparison(self);
                } else {
                    if self.graph.open.is_none() {
                        self.enter_graph_mode();
                    }
                    self.run_graph();
                }
            }
            A::Copy => self.copy_contours(),
            A::Paste => self.paste_contours(),
            A::CopySelectedGlyphs => self.copy_selected_glyphs_as_text(),
            A::SelectAll => {
                if self.filters.missing_review.is_some() {
                    self.toggle_select_all_missing();
                } else if matches!(self.mode, Mode::Editor(_)) {
                    let mut session = (*self.session).clone();
                    if self.tool == Tool::Metaball {
                        session.select_all_metaballs();
                    } else {
                        session.select_all();
                    }
                    self.session = Arc::new(session);
                    self.refresh_command_coordinates();
                }
            }
            A::DeselectAll => {
                if self.filters.missing_review.is_some() {
                    self.filters.missing_review = None;
                } else if matches!(self.mode, Mode::Editor(_)) {
                    let mut session = (*self.session).clone();
                    session.selection.clear();
                    self.session = Arc::new(session);
                    self.refresh_command_coordinates();
                }
            }
            A::InvertSelection => {
                if matches!(self.mode, Mode::Editor(_)) {
                    let mut session = (*self.session).clone();
                    let all: std::collections::HashSet<_> =
                        session.points().into_iter().map(|point| point.id).collect();
                    session.selection = all.difference(&session.selection).copied().collect();
                    self.session = Arc::new(session);
                    self.refresh_command_coordinates();
                }
            }
        }
    }

    /// Copy the selected contours, or all of them when nothing is
    /// selected.
    pub(crate) fn copy_contours(&mut self) {
        if !matches!(self.mode, Mode::Editor(_)) {
            return;
        }
        let Some(address) = self.font.active_layer_address(&self.session.glyph_name) else {
            self.note = "The active glyph layer is unavailable".into();
            return;
        };
        let Some(layer) = self
            .font
            .project
            .document_layer(&address.glyph, &address.layer)
        else {
            self.note = "The active glyph layer is unavailable".into();
            return;
        };
        let selected = self.session.canonical_selection(layer);
        let Ok(copied) = layer.copy_contours(&selected) else {
            self.note = "The point selection changed before copying".into();
            return;
        };
        self.clipboard = copied;
        self.note = match self.clipboard.len() {
            0 => "nothing to copy".into(),
            1 => "copied 1 contour".into(),
            n => format!("copied {n} contours"),
        };
    }

    /// Paste the copied contours into the open glyph, with undo.
    pub(crate) fn paste_contours(&mut self) {
        if !matches!(self.mode, Mode::Editor(_)) || self.clipboard.is_empty() {
            return;
        }
        let glyph = self.session.glyph_name.clone();
        if self.font.index_of(&glyph).is_none() {
            return;
        }
        let Some(address) = self.font.active_layer_address(&glyph) else {
            self.note = "The active glyph layer is unavailable".into();
            return;
        };
        let Ok(mut transaction) = self.font.project.begin_document_layer_transaction(&address)
        else {
            self.note = "The active glyph layer changed before pasting".into();
            return;
        };
        let Ok(pasted) = transaction.draft_mut().paste_contours(&self.clipboard) else {
            self.note = "The copied contours are no longer valid".into();
            return;
        };
        let Ok(runebender::font::project::DocumentEditOutcome::Changed { change, .. }) = self
            .font
            .project
            .commit_document_layer_transaction(transaction)
        else {
            self.note = "The active glyph layer changed before pasting".into();
            return;
        };
        self.refresh_changed_glyphs(&change);
        self.remember_layer_selection(
            "paste contours",
            (
                self.session.selected_component,
                self.session.selected_component,
            ),
        );
        if self.reload_canonical_layer(&address)
            && let Some(layer) = self
                .font
                .project
                .document_layer(&address.glyph, &address.layer)
        {
            let mut session = (*self.session).clone();
            session.select_canonical_points(layer, &pasted.points);
            self.session = Arc::new(session);
            self.refresh_command_coordinates();
            if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                tab.session = self.session.clone();
            }
        }
        self.note = format!("pasted {} contours", self.clipboard.len());
    }

    /// The encoded characters of the current glyph-grid selection.
    fn selected_glyph_text(&self) -> String {
        let mut indices: Vec<usize> = self.multi_selected.iter().copied().collect();
        if let Some(index) = self.selected
            && !indices.contains(&index)
        {
            indices.push(index);
        }
        let mut glyphs: Vec<_> = indices
            .into_iter()
            .filter_map(|index| self.font.glyphs.get(index))
            .collect();
        glyphs.sort_by(|a, b| a.name.cmp(&b.name));
        glyphs
            .into_iter()
            .filter_map(|glyph| glyph.codepoint)
            .collect()
    }

    /// Copy selected glyphs' encoded characters to the system clipboard.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn copy_selected_glyphs_as_text(&mut self) {
        use copypasta::ClipboardProvider as _;

        let text = self.selected_glyph_text();
        if text.is_empty() {
            self.note = "Nothing encoded to copy".into();
            return;
        }
        self.note = match copypasta::ClipboardContext::new()
            .and_then(|mut clipboard| clipboard.set_contents(text.clone()))
        {
            Ok(()) => format!("Copied {} character(s)", text.chars().count()),
            Err(error) => format!("Clipboard: {error}"),
        };
    }

    /// Copy the open glyph's outline into the canonical background layer.
    pub(crate) fn send_to_background(&mut self) {
        if !matches!(self.mode, Mode::Editor(_)) {
            return;
        }
        let Some(address) = self.font.active_layer_address(&self.session.glyph_name) else {
            return;
        };
        match self
            .font
            .project
            .copy_document_layer_to_background(&address)
        {
            Ok(Some((group, change))) => {
                self.record_document_group(group, &change, DocumentGroupScope::Contextual);
                self.show_background = true;
                self.modified = true;
                self.note = "sent to background".into();
            }
            Ok(None) => {
                self.show_background = true;
                self.note = "background is already current".into();
            }
            Err(error) => self.note = format!("Background: {error}"),
        }
    }

    /// Exchange foreground and background contours through the shared grouped history.
    pub(crate) fn swap_background(&mut self) {
        if !matches!(self.mode, Mode::Editor(_)) {
            return;
        }
        let Some(address) = self.font.active_layer_address(&self.session.glyph_name) else {
            return;
        };
        if self
            .font
            .project
            .document_background_layer(&address.glyph, address.layer.source)
            .is_none()
        {
            self.note = "no background to swap".into();
            return;
        }
        match self
            .font
            .project
            .swap_document_layer_with_background(&address)
        {
            Ok(Some((group, change))) => {
                self.record_document_group(group, &change, DocumentGroupScope::Contextual);
                self.modified = true;
                self.note = "swapped with background".into();
            }
            Ok(None) => self.note = "foreground and background are unchanged".into(),
            Err(error) => self.note = format!("Background: {error}"),
        }
    }

    /// Remove the open glyph's background without retaining unrelated document state.
    pub(crate) fn clear_background(&mut self) {
        if !matches!(self.mode, Mode::Editor(_)) {
            return;
        }
        let Some(source) = self.font.project.source_id(self.font.active()) else {
            return;
        };
        match self
            .font
            .project
            .clear_document_background(&self.session.glyph_name, source)
        {
            Ok(Some((group, change))) => {
                self.record_document_group(group, &change, DocumentGroupScope::Contextual);
                self.modified = true;
                self.note = "cleared background".into();
            }
            Ok(None) => self.note = "no background to clear".into(),
            Err(error) => self.note = format!("Background: {error}"),
        }
    }

    /// Audit kerning pairs and cross-master kerning groups for the active master.
    #[allow(
        dead_code,
        reason = "retained while the Kerning section is reorganized in the inspector"
    )]
    pub(crate) fn command_audit_kerning(&mut self) {
        let report = runebender::analysis::kerning_audit::audit_kerning(
            &self.font.project,
            self.font.active(),
        );
        let summary = report.summary_line();
        self.inspector.kerning_audit_note = Some(summary.clone());
        self.note = summary;
    }

    /// Delete redundant kerning pairs whose values match their inherited group fallback.
    #[allow(
        dead_code,
        reason = "retained while the Kerning section is reorganized in the inspector"
    )]
    pub(crate) fn command_compress_redundant_kerning(&mut self) {
        let report = runebender::analysis::kerning_audit::audit_kerning(
            &self.font.project,
            self.font.active(),
        );
        if report.redundant_pairs.is_empty() {
            self.inspector.kerning_audit_note = Some(report.summary_line());
            self.note = "No redundant kerning pairs to compress".into();
            return;
        }
        let pairs: Vec<(String, String)> = report
            .redundant_pairs
            .into_iter()
            .map(|(first, second, _)| (first, second))
            .collect();
        let removed = self.remove_active_kerning_pairs(&pairs, "compress redundant kerning");
        let updated = runebender::analysis::kerning_audit::audit_kerning(
            &self.font.project,
            self.font.active(),
        );
        let noun = if removed == 1 { "pair" } else { "pairs" };
        let note = format!("Compressed {removed} redundant kerning {noun}");
        self.inspector.kerning_audit_note = Some(format!("{note} · {}", updated.summary_line()));
        self.note = note;
    }

    /// Delete zero-valued kerning pairs that do not override a non-zero group pair.
    #[allow(
        dead_code,
        reason = "retained while the Kerning section is reorganized in the inspector"
    )]
    pub(crate) fn command_purge_zero_kerning(&mut self) {
        let report = runebender::analysis::kerning_audit::audit_kerning(
            &self.font.project,
            self.font.active(),
        );
        if report.zero_pairs.is_empty() {
            self.inspector.kerning_audit_note = Some(report.summary_line());
            self.note = "No safe zero kerning pairs to purge".into();
            return;
        }
        let removed = self.remove_active_kerning_pairs(&report.zero_pairs, "purge zero kerning");
        let updated = runebender::analysis::kerning_audit::audit_kerning(
            &self.font.project,
            self.font.active(),
        );
        let noun = if removed == 1 { "pair" } else { "pairs" };
        let note = format!("Purged {removed} zero kerning {noun}");
        self.inspector.kerning_audit_note = Some(format!("{note} · {}", updated.summary_line()));
        self.note = note;
    }

    /// Advance or rewind the curated kerning pair queue modulo its length.
    #[allow(
        dead_code,
        reason = "retained while the Kerning section is reorganized in the inspector"
    )]
    pub(crate) fn kerning_queue_step(&mut self, delta: isize) {
        let queue =
            runebender::analysis::kerning_audit::default_kerning_pair_queue(&self.font.project);
        let len = queue.len();
        if len == 0 {
            self.inspector.kerning_queue_index = 0;
            return;
        }
        let current = self.inspector.kerning_queue_index % len;
        let step = delta.unsigned_abs() % len;
        self.inspector.kerning_queue_index = if delta >= 0 {
            (current + step) % len
        } else {
            (current + len - step) % len
        };
    }

    /// Open the active kerning queue pair in Editor mode with its spacing context in `Tool::Text`.
    #[allow(
        dead_code,
        reason = "retained while the Kerning section is reorganized in the inspector"
    )]
    pub(crate) fn kerning_queue_open_in_text(&mut self) {
        let queue =
            runebender::analysis::kerning_audit::default_kerning_pair_queue(&self.font.project);
        if queue.is_empty() {
            self.note = "No kerning queue pairs available in this font".into();
            return;
        }
        let index = self.inspector.kerning_queue_index % queue.len();
        self.inspector.kerning_queue_index = index;
        let pair = &queue[index];
        let Some(glyph_index) = self.font.index_of(&pair.first) else {
            self.note = format!("Glyph {} is unavailable in the active master", pair.first);
            return;
        };
        let label = format!("{} · {}", pair.first, pair.second);
        let context = pair.context.clone();
        self.open_glyph(glyph_index);
        self.set_editor_text(context);
        self.select_tool(Tool::Text);
        self.note = format!("Kerning {label}");
    }

    #[allow(
        dead_code,
        reason = "retained while the Kerning section is reorganized in the inspector"
    )]
    fn remove_active_kerning_pairs(
        &mut self,
        pairs: &[(String, String)],
        history_label: &str,
    ) -> usize {
        use runebender::font::canonical_metadata::{
            FIRST_KERN_GROUP_PREFIX, KerningParticipant, KerningSide, SECOND_KERN_GROUP_PREFIX,
        };

        if pairs.is_empty() {
            return 0;
        }
        let Some(source) = self.font.project.source_id(self.font.active()) else {
            return 0;
        };
        let Some(mut metadata) = self.font.project.document_font_metadata(source).cloned() else {
            return 0;
        };
        let parse = |raw: &str, side: KerningSide| -> Option<KerningParticipant> {
            let opposite_prefix = match side {
                KerningSide::First => SECOND_KERN_GROUP_PREFIX,
                KerningSide::Second => FIRST_KERN_GROUP_PREFIX,
            };
            if raw.starts_with(side.prefix()) {
                KerningParticipant::group(side, raw).ok()
            } else if raw.starts_with(opposite_prefix) {
                Some(KerningParticipant::Preserved(raw.to_owned()))
            } else {
                KerningParticipant::glyph(raw).ok()
            }
        };
        let mut removed = 0_usize;
        for (first, second) in pairs {
            let (Some(left), Some(right)) = (
                parse(first, KerningSide::First),
                parse(second, KerningSide::Second),
            ) else {
                continue;
            };
            if metadata.set_kerning_pair(left, right, None) == Ok(true) {
                removed += 1;
            }
        }
        if removed == 0 {
            return 0;
        }
        let history = self.font.project.begin_document_source_metadata_history();
        if !matches!(
            self.font
                .project
                .edit_document_source_metadata(source, |draft| {
                    draft.set_font_metadata(metadata);
                    Ok(())
                }),
            Ok(runebender::font::project::DocumentEditOutcome::Changed { .. })
        ) {
            return 0;
        }
        self.modified = true;
        if self
            .font
            .project
            .record_document_source_metadata_history(history)
        {
            self.font
                .project
                .name_latest_document_history_group(history_label);
        }
        removed
    }

    pub(crate) fn apply_op(&mut self, f: impl FnOnce(&mut Session) -> bool) {
        if !matches!(self.mode, Mode::Editor(_)) || !self.on_active_master() {
            return;
        }
        let mut sess = (*self.session).clone();
        if f(&mut sess) && self.sync_session_from(&mut sess) == SessionSyncOutcome::Changed {
            self.finish_open_glyph_refresh();
            self.refresh_command_coordinates();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn projected_glyph(session: &Session) -> norad::Glyph {
        session
            .projected_glyph()
            .expect("an editor session has a canonical layer")
    }

    fn rectangle(name: &str, x0: f64, x1: f64) -> norad::Glyph {
        let mut glyph = norad::Glyph::new(name);
        glyph.width = 500.0;
        if let Some(character) = name.chars().next().filter(|_| name.chars().count() == 1) {
            glyph.codepoints = norad::Codepoints::new([character]);
        }
        let mut contour = norad::Contour::default();
        for (x, y) in [(x0, 0.0), (x1, 0.0), (x1, 500.0), (x0, 500.0)] {
            contour.points.push(norad::ContourPoint::new(
                x,
                y,
                norad::PointType::Line,
                false,
                None,
                None,
            ));
        }
        glyph.contours.push(contour);
        glyph
    }

    #[test]
    fn removing_another_glyph_preserves_the_live_tab_and_rebinds_its_index() {
        for removed in ["A", "C", "D"] {
            let mut app = Workspace::untitled().unwrap();
            app.tabs.clear();
            app.active_tab = 0;
            app.open_glyph_tab("A");
            app.new_tab();
            app.open_glyph_tab("B");
            app.open_glyph_tab("C");
            app.activate_tab(2);
            let identity = app.tabs[app.active_tab].text_context_id;
            let session = app.session.clone();
            app.selected = app.font.index_of(removed);
            app.command_remove_glyph();

            let index = app.font.index_of("B").unwrap();
            assert!(matches!(app.mode, Mode::Editor(current) if current == index));
            assert_eq!(app.selected, Some(index));
            assert_eq!(app.tabs[app.active_tab].text_context_id, identity);
            assert!(Arc::ptr_eq(&app.session, &session));
            assert!(app.tabs.iter().all(|tab| tab.session.glyph_name != removed));
            // Switching must not park B into the tab that shifted into its former slot.
            let other = if removed == "C" { "A" } else { "C" };
            app.open_glyph_tab(other);
            app.open_glyph_tab("B");
            assert_eq!(app.tabs[app.active_tab].text_context_id, identity);
            assert_eq!(app.session.glyph_name, "B");
        }
    }

    #[test]
    fn removing_active_glyph_selects_the_next_surviving_tab() {
        let mut app = Workspace::untitled().unwrap();
        app.tabs.clear();
        app.active_tab = 0;
        app.open_glyph_tab("A");
        app.new_tab();
        app.open_glyph_tab("B");
        app.open_glyph_tab("C");
        app.activate_tab(1);
        app.command_remove_glyph();
        assert_eq!(app.session.glyph_name, "B");
        assert_eq!(app.active_tab, 0);
        assert_eq!(app.tabs[1].session.glyph_name, "C");
        assert!(matches!(app.mode, Mode::Editor(index) if Some(index) == app.font.index_of("B")));
    }

    #[test]
    fn removing_the_last_tab_clears_the_deleted_session_without_changing_other_surfaces() {
        for mode in [Mode::Editor(0), Mode::Overview, Mode::Graph] {
            let mut app = Workspace::untitled().unwrap();
            app.tabs.clear();
            app.active_tab = 0;
            app.open_glyph_tab("A");
            let was_graph = matches!(mode, Mode::Graph);
            app.mode = mode;
            app.command_remove_glyph();
            assert!(app.tabs.is_empty());
            assert_eq!(app.active_tab, 0);
            assert_ne!(app.session.glyph_name, "A");
            assert_eq!(app.selected, None);
            assert_eq!(app.selected_points(), 0);
            assert_eq!(matches!(app.mode, Mode::Graph), was_graph);
            assert!(!matches!(app.mode, Mode::Editor(_)));
        }
    }

    #[test]
    fn disabling_component_alignment_allows_moving_one_component() {
        let path = std::env::temp_dir().join(format!(
            "runebender-component-alignment-{}.ufo",
            std::process::id()
        ));
        let mut font = norad::Font::new();
        font.default_layer_mut()
            .insert_glyph(rectangle("base", 0.0, 100.0));
        let mut composite = norad::Glyph::new("composite");
        composite.width = 500.0;
        composite.components.push(norad::Component::new(
            norad::Name::new("base").expect("valid base glyph name"),
            norad::AffineTransform::default(),
            None,
        ));
        font.default_layer_mut().insert_glyph(composite);
        font.save(&path).expect("fixture saves");

        let mut app = Workspace::open(&path).expect("fixture opens");
        let index = app.font.index_of("composite").expect("composite exists");
        app.open_glyph(index);
        assert!(Arc::make_mut(&mut app.session).select_component(0));
        assert_eq!(app.session.selected_component_aligned(), Some(true));
        assert!(!Arc::make_mut(&mut app.session).drag_component_by(-20.0, 0.0));

        app.command_toggle_component_alignment();
        assert_eq!(app.session.selected_component_aligned(), Some(false));
        assert!(Arc::make_mut(&mut app.session).drag_component_by(-20.0, 0.0));
        std::fs::remove_dir_all(path).expect("fixture removed");
    }

    #[test]
    fn inspector_stroke_and_curve_commands_update_the_document_and_undo() {
        use norad::{Contour, ContourPoint, PointType};
        let path = std::env::temp_dir().join(format!(
            "runebender-inspector-effects-{}.ufo",
            std::process::id()
        ));
        let mut glyph = norad::Glyph::new("curve");
        glyph.width = 500.0;
        glyph.contours.push(Contour::new(
            vec![
                ContourPoint::new(0.0, 0.0, PointType::Move, false, None, None),
                ContourPoint::new(0.0, 10.0, PointType::OffCurve, false, None, None),
                ContourPoint::new(50.0, 100.0, PointType::OffCurve, false, None, None),
                ContourPoint::new(100.0, 100.0, PointType::Curve, false, None, None),
            ],
            None,
        ));
        let original = glyph.contours.clone();
        let mut font = norad::Font::new();
        font.default_layer_mut().insert_glyph(glyph);
        font.save(&path).unwrap();
        let mut app = Workspace::open(&path).unwrap();
        let index = app.font.index_of("curve").unwrap();
        app.open_glyph(index);
        for input in ["", "invalid", "NaN", "inf", "0", "-10"] {
            app.inspector.stroke_buf = input.into();
            app.command_expand_stroke();
        }
        assert!(!app.modified);
        app.inspector.stroke_buf = "20".into();
        app.command_expand_stroke();
        assert_ne!(projected_glyph(&app.session).contours, original);
        assert_eq!(app.session.advance(), 500.0);
        assert_eq!(app.history_step_count(false), 1);
        app.undo_active_edit(false);
        assert_eq!(projected_glyph(&app.session).contours, original);
        use crate::application::command::AppAction;
        app.dispatch(AppAction::CubicsToQuads);
        let quadratic = projected_glyph(&app.session).contours;
        assert!(
            quadratic[0]
                .points
                .iter()
                .any(|p| p.typ == PointType::QCurve)
        );
        app.dispatch(AppAction::QuadsToCubics);
        let cubic = projected_glyph(&app.session).contours;
        assert!(cubic[0].points.iter().any(|p| p.typ == PointType::Curve));
        assert!(cubic[0].points.iter().all(|p| p.typ != PointType::QCurve));
        app.undo_active_edit(false);
        assert_eq!(projected_glyph(&app.session).contours, quadratic);
        app.undo_active_edit(false);
        assert_eq!(projected_glyph(&app.session).contours, original);
        assert_eq!(
            norad::Font::load(&path)
                .unwrap()
                .get_glyph("curve")
                .unwrap()
                .contours,
            original
        );
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn clipboard_paste_uses_canonical_contours_and_history() {
        let path = std::env::temp_dir().join(format!(
            "runebender-canonical-clipboard-{}-{}.ufo",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the system clock is after the Unix epoch")
                .as_nanos(),
        ));
        let mut font = norad::Font::new();
        font.default_layer_mut()
            .insert_glyph(rectangle("A", 50.0, 450.0));
        font.save(&path).expect("the fixture saves");

        let mut workspace = Workspace::open(&path).expect("the fixture opens");
        let index = workspace.font.index_of("A").expect("A exists");
        workspace.open_glyph(index);
        let selected = workspace
            .session
            .point_id_at(0, 0)
            .expect("the first point has canonical identity");
        Arc::make_mut(&mut workspace.session)
            .selection
            .insert(selected);
        workspace.copy_contours();
        assert_eq!(workspace.clipboard.len(), 1);

        workspace.paste_contours();
        assert_eq!(projected_glyph(&workspace.session).contours.len(), 2);
        assert_eq!(workspace.session.selection.len(), 4);
        assert!(
            workspace
                .session
                .points()
                .iter()
                .any(|point| point.id == selected),
            "the original contour keeps its stable point identity"
        );
        assert!(
            workspace
                .session
                .selection
                .iter()
                .all(|point| *point != selected)
        );
        assert_eq!(workspace.history_step_count(false), 1);
        workspace.undo_active_edit(false);
        assert_eq!(projected_glyph(&workspace.session).contours.len(), 1);
        workspace.undo_active_edit(true);
        assert_eq!(projected_glyph(&workspace.session).contours.len(), 2);

        std::fs::remove_dir_all(path).expect("the fixture is removed");
    }

    #[test]
    fn background_actions_use_atomic_canonical_group_history() {
        let path = std::env::temp_dir().join(format!(
            "runebender-canonical-background-{}-{}.ufo",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the system clock is after the Unix epoch")
                .as_nanos(),
        ));
        let mut font = norad::Font::new();
        font.default_layer_mut()
            .insert_glyph(rectangle("A", 0.0, 100.0));
        font.save(&path).expect("the fixture saves");

        let mut workspace = Workspace::open(&path).expect("the fixture opens");
        let index = workspace.font.index_of("A").expect("A exists");
        workspace.open_glyph(index);
        let source = workspace
            .font
            .project
            .source_id(0)
            .expect("source identity");
        let foreground = workspace
            .font
            .active_layer_address("A")
            .expect("foreground address");

        workspace.send_to_background();
        let (_, background) = workspace
            .font
            .project
            .document_background_layer("A", source)
            .expect("send creates the background");
        assert_eq!(background.width(), 500.0);
        assert_eq!(
            background
                .contours()
                .next()
                .unwrap()
                .points()
                .next()
                .unwrap()
                .position()
                .x,
            0.0
        );
        assert_eq!(workspace.history_step_count(false), 1);
        workspace.send_to_background();
        assert_eq!(
            workspace.history_step_count(false),
            1,
            "a no-op adds no history"
        );

        let replacement = rectangle("A", 200.0, 300.0).contours;
        let replacement = runebender::formats::ufo::decode_contours(&replacement).unwrap();
        workspace.apply_op(move |session| session.replace_imported_contours(replacement));
        assert_eq!(workspace.history_step_count(false), 2);
        workspace.swap_background();
        assert_eq!(workspace.history_step_count(false), 3);
        let foreground_x = workspace
            .font
            .project
            .document_layer("A", &foreground.layer)
            .unwrap()
            .contours()
            .next()
            .unwrap()
            .points()
            .next()
            .unwrap()
            .position()
            .x;
        let background_x = workspace
            .font
            .project
            .document_background_layer("A", source)
            .unwrap()
            .1
            .contours()
            .next()
            .unwrap()
            .points()
            .next()
            .unwrap()
            .position()
            .x;
        assert_eq!((foreground_x, background_x), (0.0, 200.0));

        workspace.undo_active_edit(false);
        assert_eq!(
            projected_glyph(&workspace.session).contours[0].points[0].x,
            200.0
        );
        assert_eq!(
            workspace
                .font
                .project
                .document_background_layer("A", source)
                .unwrap()
                .1
                .contours()
                .next()
                .unwrap()
                .points()
                .next()
                .unwrap()
                .position()
                .x,
            0.0
        );
        workspace.undo_active_edit(true);
        assert_eq!(
            projected_glyph(&workspace.session).contours[0].points[0].x,
            0.0
        );

        workspace.clear_background();
        assert!(
            workspace
                .font
                .project
                .document_background_layer("A", source)
                .is_none()
        );
        workspace.undo_active_edit(false);
        assert!(
            workspace
                .font
                .project
                .document_background_layer("A", source)
                .is_some()
        );
        assert!(workspace.save());

        let reopened = Workspace::open(&path).expect("the saved fixture reopens");
        assert!(
            reopened
                .font
                .project
                .document_background_layer("A", source)
                .is_some()
        );
        std::fs::remove_dir_all(path).expect("the fixture is removed");
    }

    #[test]
    fn duplicate_repeat_reapplies_the_last_transform_in_canonical_history() {
        let path = std::env::temp_dir().join(format!(
            "runebender-canonical-duplicate-repeat-{}-{}.ufo",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the system clock is after the Unix epoch")
                .as_nanos(),
        ));
        let mut font = norad::Font::new();
        let mut glyph = rectangle("A", 0.0, 100.0);
        glyph.contours.extend(rectangle("B", 200.0, 300.0).contours);
        font.default_layer_mut().insert_glyph(glyph);
        font.save(&path).expect("the fixture saves");

        let mut workspace = Workspace::open(&path).expect("the fixture opens");
        let index = workspace.font.index_of("A").expect("A exists");
        workspace.open_glyph(index);
        assert_eq!(Arc::make_mut(&mut workspace.session).select_contour(0), 4);
        workspace.apply_op(|session| session.rotate_90());
        assert_eq!(workspace.history_step_count(false), 1);

        workspace.apply_op(|session| session.duplicate_repeat());
        let glyph = projected_glyph(&workspace.session);
        assert_eq!(glyph.contours.len(), 3);
        assert_ne!(glyph.contours[2], glyph.contours[0]);
        let duplicate_ids = (0..4)
            .map(|point| {
                workspace
                    .session
                    .point_id_at(2, point)
                    .expect("the duplicate point has canonical identity")
            })
            .collect::<std::collections::HashSet<_>>();
        assert_eq!(workspace.session.selection, duplicate_ids);
        assert_eq!(workspace.history_step_count(false), 2);
        workspace.undo_active_edit(false);
        assert_eq!(projected_glyph(&workspace.session).contours.len(), 2);
        workspace.undo_active_edit(true);
        assert_eq!(projected_glyph(&workspace.session).contours.len(), 3);

        std::fs::remove_dir_all(path).expect("the fixture is removed");
    }

    #[test]
    fn hyper_pen_commits_stable_canonical_contour_steps() {
        let path = std::env::temp_dir().join(format!(
            "runebender-canonical-hyper-{}-{}.ufo",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the system clock is after the Unix epoch")
                .as_nanos(),
        ));
        let mut font = norad::Font::new();
        font.default_layer_mut()
            .insert_glyph(rectangle("A", 0.0, 100.0));
        font.save(&path).expect("the fixture saves");

        let mut workspace = Workspace::open(&path).expect("the fixture opens");
        let index = workspace.font.index_of("A").expect("A exists");
        workspace.open_glyph(index);
        let mut session = (*workspace.session).clone();

        session.hyper_add(200.0, 0.0, false);
        assert_eq!(
            workspace.sync_session_from(&mut session),
            SessionSyncOutcome::Changed
        );
        assert!(session.hyper_is_active());
        assert_eq!(
            session.first_contour_point(),
            Some(kurbo::Point::new(200.0, 0.0))
        );

        session.hyper_add(300.0, 100.0, false);
        assert_eq!(
            workspace.sync_session_from(&mut session),
            SessionSyncOutcome::Changed
        );
        session.hyper_add(200.0, 200.0, true);
        assert_eq!(
            workspace.sync_session_from(&mut session),
            SessionSyncOutcome::Changed
        );
        session.hyper_close();
        assert_eq!(
            workspace.sync_session_from(&mut session),
            SessionSyncOutcome::Changed
        );
        assert!(!session.hyper_is_active());

        let glyph = projected_glyph(&session);
        assert_eq!(glyph.contours.len(), 2);
        assert_eq!(glyph.contours[1].points.len(), 3);
        assert_ne!(glyph.contours[1].points[0].typ, norad::PointType::Move);
        assert_eq!(workspace.history_step_count(false), 4);
        std::fs::remove_dir_all(path).expect("the fixture is removed");
    }

    #[test]
    fn point_drag_cancel_noop_and_commit_use_one_canonical_history_step() {
        let path = std::env::temp_dir().join(format!(
            "runebender-canonical-point-drag-{}-{}.ufo",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the system clock is after the Unix epoch")
                .as_nanos(),
        ));
        let mut font = norad::Font::new();
        font.default_layer_mut()
            .insert_glyph(rectangle("A", 50.0, 450.0));
        font.save(&path).expect("the fixture saves");

        let mut workspace = Workspace::open(&path).expect("the fixture opens");
        let index = workspace.font.index_of("A").expect("A exists");
        workspace.open_glyph(index);
        let selected = workspace.session.point_id_at(0, 0).unwrap();
        Arc::make_mut(&mut workspace.session)
            .selection
            .insert(selected);

        let mut cancelled = (*workspace.session).clone();
        cancelled.begin_point_drag();
        assert!(cancelled.drag_points_to((20.0, 10.0), false));
        cancelled.cancel_point_drag();
        workspace.sync_session_from(&mut cancelled);
        assert_eq!(
            projected_glyph(&workspace.session).contours[0].points[0].x,
            50.0
        );
        assert!(workspace.history_step_count(false) == 0);

        let mut no_op = (*workspace.session).clone();
        no_op.begin_point_drag();
        no_op.end_point_drag();
        workspace.sync_session_from(&mut no_op);
        assert!(workspace.history_step_count(false) == 0);

        let mut committed = (*workspace.session).clone();
        committed.begin_point_drag();
        assert!(committed.drag_points_to((30.0, 10.0), false));
        committed.end_point_drag();
        workspace.sync_session_from(&mut committed);
        assert_eq!(
            projected_glyph(&workspace.session).contours[0].points[0].x,
            80.0
        );
        assert_eq!(workspace.history_step_count(false), 1);
        workspace.undo_active_edit(false);
        assert_eq!(
            projected_glyph(&workspace.session).contours[0].points[0].x,
            50.0
        );

        std::fs::remove_dir_all(path).expect("the fixture is removed");
    }

    #[test]
    fn rejected_session_transaction_never_falls_back_to_a_legacy_write() {
        let path = std::env::temp_dir().join(format!(
            "runebender-rejected-session-{}-{}.ufo",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the system clock is after the Unix epoch")
                .as_nanos(),
        ));
        let mut font = norad::Font::new();
        font.default_layer_mut()
            .insert_glyph(rectangle("A", 50.0, 450.0));
        font.save(&path).expect("the fixture saves");

        let mut workspace = Workspace::open(&path).expect("the fixture opens");
        let index = workspace.font.index_of("A").expect("A exists");
        workspace.open_glyph(index);
        let selected = workspace.session.point_id_at(0, 0).unwrap();
        let mut stale = (*workspace.session).clone();
        stale.selection.insert(selected);
        assert!(stale.nudge(20.0, 0.0));

        workspace
            .font
            .project
            .remove_document_glyph("A")
            .expect("the canonical glyph is removed before the stale edit commits");
        let undo_steps = workspace.history_step_count(false);
        assert!(!workspace.modified);

        let outcome = workspace.sync_session_from(&mut stale);
        assert_eq!(outcome, SessionSyncOutcome::Rejected);
        assert_eq!(
            workspace.sync_session_from(&mut stale),
            SessionSyncOutcome::Rejected
        );
        assert_eq!(workspace.history_step_count(false), undo_steps);
        assert!(!workspace.modified);
        assert!(workspace.font.project.document_glyph("A").is_none());
        assert!(workspace.font.font_snapshot().get_glyph("A").is_none());
        assert!(workspace.note.contains("could not be reloaded"));

        std::fs::remove_dir_all(path).expect("the fixture is removed");
    }

    #[test]
    fn update_metrics_applies_reference_keys() {
        use kurbo::Shape as _;

        let path = std::env::temp_dir().join(format!(
            "runebender-xilem-update-metrics-{}-{}.ufo",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the system clock is after the Unix epoch")
                .as_nanos(),
        ));
        let mut font = norad::Font::new();
        font.default_layer_mut()
            .insert_glyph(rectangle("n", 50.0, 450.0));
        let mut h = rectangle("h", 0.0, 400.0);
        runebender::formats::metadata::metrics_keys::write_metrics_key(&mut h, true, "=n+10");
        runebender::formats::metadata::metrics_keys::write_metrics_key(&mut h, false, "=n");
        font.default_layer_mut().insert_glyph(h);
        font.save(&path).expect("the fixture saves");

        let mut workspace = Workspace::open(&path).expect("the fixture opens");
        workspace.selected = None;
        workspace.multi_selected = Arc::new(
            [
                workspace.font.index_of("n").expect("n exists"),
                workspace.font.index_of("h").expect("h exists"),
            ]
            .into_iter()
            .collect(),
        );
        assert_eq!(workspace.selected_glyph_text(), "hn");
        workspace.dispatch(crate::application::command::AppAction::UpdateMetrics);
        let h = workspace.font.index_of("h").expect("h remains present");
        assert_eq!(workspace.font.glyphs[h].ink.x0, 60.0);
        assert_eq!(
            workspace.font.font_snapshot().get_glyph("h").unwrap().width,
            510.0
        );
        let address = workspace.font.active_layer_address("h").unwrap();
        workspace.dispatch(crate::application::command::AppAction::Undo);
        assert_eq!(
            workspace
                .font
                .project
                .document_layer("h", &address.layer)
                .unwrap()
                .width(),
            500.0
        );
        assert_eq!(
            workspace
                .font
                .project
                .document_layer_path(&address)
                .unwrap()
                .bounding_box()
                .x0,
            0.0
        );
        workspace.dispatch(crate::application::command::AppAction::Redo);
        assert!(workspace.modified);
        assert!(workspace.save());
        let reopened = Workspace::open(&path).expect("the saved fixture reopens");
        let address = reopened.font.active_layer_address("h").unwrap();
        assert_eq!(
            reopened
                .font
                .project
                .document_layer("h", &address.layer)
                .unwrap()
                .width(),
            510.0
        );
        assert_eq!(
            reopened
                .font
                .project
                .document_layer_path(&address)
                .unwrap()
                .bounding_box()
                .x0,
            60.0
        );

        std::fs::remove_dir_all(path).expect("the fixture is removed");
    }

    fn two_source_workspace(fonts: [norad::Font; 2]) -> Workspace {
        use runebender::font::project::{Project, SourceInput};

        let document = norad::designspace::DesignSpaceDocument {
            format: 5.0,
            axes: vec![norad::designspace::Axis {
                name: "Weight".into(),
                tag: "wght".into(),
                minimum: Some(400.0),
                default: 400.0,
                maximum: Some(700.0),
                hidden: false,
                map: None,
                values: None,
                label_names: Vec::new(),
                ..Default::default()
            }],
            sources: [("Regular.ufo", 400.0), ("Bold.ufo", 700.0)]
                .into_iter()
                .map(|(filename, value)| norad::designspace::Source {
                    familyname: None,
                    stylename: None,
                    name: None,
                    filename: filename.into(),
                    layer: None,
                    location: vec![norad::designspace::Dimension {
                        name: "Weight".into(),
                        xvalue: Some(value),
                        uservalue: None,
                        yvalue: None,
                    }],
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let mut fonts = fonts.into_iter();
        let project = Project::from_designspace(document, |filename| {
            Ok(SourceInput::from_font(
                fonts.next().expect("one supplied font per source"),
                filename.into(),
            ))
        })
        .unwrap();
        Workspace::from_model(
            crate::application::state::font_model::FontModel::from_project(project),
        )
        .unwrap()
    }

    #[test]
    fn update_metrics_consumer_undo_redo_restores_all_glyphs_and_masters() {
        use kurbo::Shape as _;
        use runebender::formats::metadata::metrics_keys::write_metrics_key;

        let fonts = [(50.0, 450.0), (80.0, 420.0)].map(|(left, right)| {
            let mut font = norad::Font::new();
            font.default_layer_mut()
                .insert_glyph(rectangle("n", left, right));
            for (name, reference) in [("b", "=h"), ("h", "=n+10")] {
                let mut glyph = rectangle(name, 0.0, 400.0);
                write_metrics_key(&mut glyph, true, reference);
                write_metrics_key(&mut glyph, false, if name == "h" { "=n" } else { "=h" });
                font.default_layer_mut().insert_glyph(glyph);
            }
            font
        });
        let mut app = two_source_workspace(fonts);
        app.selected = None;
        let before = app.font.project.document_snapshot();
        app.dispatch(crate::application::command::AppAction::UpdateMetrics);
        assert_eq!(app.history_step_count(false), 1);
        for (source, (left, width)) in app
            .font
            .project
            .document_sources()
            .zip([(60.0, 510.0), (90.0, 570.0)])
        {
            for glyph in ["b", "h"] {
                let address = runebender::font::variable::GlyphLayerAddress {
                    glyph: glyph.into(),
                    layer: source.default_layer(),
                };
                assert_eq!(
                    app.font
                        .project
                        .document_layer_path(&address)
                        .unwrap()
                        .bounding_box()
                        .x0,
                    left
                );
                assert_eq!(
                    app.font
                        .project
                        .document_layer(glyph, &address.layer)
                        .unwrap()
                        .width(),
                    width
                );
            }
        }
        let after = app.font.project.document_snapshot();
        assert_ne!(before, after);
        app.set_master(1);
        app.mode = Mode::Graph;
        assert!(app.can_overview_history_step(false));
        app.dispatch(crate::application::command::AppAction::Undo);
        assert_eq!(app.font.project.document_snapshot(), before);
        app.dispatch(crate::application::command::AppAction::Redo);
        assert_eq!(app.font.project.document_snapshot(), after);
        app.dispatch(crate::application::command::AppAction::UpdateMetrics);
        assert_eq!(
            app.history_step_count(false),
            1,
            "an in-sync command adds no history"
        );
        app.open_glyph(app.font.index_of("n").unwrap());
        app.dispatch(crate::application::command::AppAction::Undo);
        assert_eq!(app.font.project.document_snapshot(), before);
        app.dispatch(crate::application::command::AppAction::UpdateMetrics);
        assert_eq!(app.history_step_count(false), 1);
        assert_eq!(app.font.project.document_snapshot(), after);
        assert!(app.can_editor_history_step(false));
        app.dispatch(crate::application::command::AppAction::Undo);
        assert_eq!(app.font.project.document_snapshot(), before);
        app.dispatch(crate::application::command::AppAction::Redo);
        assert_eq!(app.font.project.document_snapshot(), after);
    }

    fn mask_font(masked: bool) -> norad::Font {
        let mut font = norad::Font::new();
        let mut glyph = rectangle("A", 0.0, 200.0);
        if masked {
            glyph
                .contours
                .extend(rectangle("cut", 50.0, 150.0).contours);
            glyph.lib.insert(
                runebender::formats::metadata::lib_keys::MASKS_KEY.into(),
                plist::Value::Array(vec![plist::Value::Integer(1.into())]),
            );
        }
        font.default_layer_mut().insert_glyph(glyph);
        font
    }

    #[test]
    fn bake_masks_consumer_history_restores_two_sources_and_inactive_only_changes() {
        for active_masked in [true, false] {
            for editor in [false, true] {
                let mut app = two_source_workspace([mask_font(active_masked), mask_font(true)]);
                app.selected = app.font.index_of("A");
                if editor {
                    app.open_glyph(app.selected.unwrap());
                }
                let before = app.font.project.document_snapshot();
                app.dispatch(crate::application::command::AppAction::BakeMasks);
                let after = app.font.project.document_snapshot();
                assert_ne!(before, after);
                assert_eq!(app.history_step_count(false), 1);
                let group = app
                    .font
                    .project
                    .next_document_history_group(runebender::font::history::HistoryDirection::Undo)
                    .unwrap();
                let addresses = app.font.project.document_history_group_layers(group);
                assert_eq!(addresses.len(), if active_masked { 2 } else { 1 });
                if !active_masked {
                    assert_ne!(
                        addresses[0].layer.source,
                        app.font.project.source_id(0).unwrap()
                    );
                }
                app.dispatch(crate::application::command::AppAction::Undo);
                assert_eq!(app.font.project.document_snapshot(), before);
                app.dispatch(crate::application::command::AppAction::Redo);
                assert_eq!(app.font.project.document_snapshot(), after);
                app.dispatch(crate::application::command::AppAction::BakeMasks);
                assert_eq!(
                    app.history_step_count(false),
                    1,
                    "already baked adds no history"
                );
            }
        }
    }

    #[test]
    fn stale_multi_source_command_undo_never_replays_a_partial_group() {
        let mut app = two_source_workspace([mask_font(true), mask_font(true)]);
        app.selected = app.font.index_of("A");
        app.dispatch(crate::application::command::AppAction::BakeMasks);
        let source = app.font.project.source_id(1).unwrap();
        let layer = app
            .font
            .project
            .document_source(source)
            .unwrap()
            .default_layer();
        app.font
            .project
            .edit_document_layer("A", &layer, |draft| {
                draft.set_width(777.0)?;
                Ok(())
            })
            .unwrap();
        let before = app.font.project.document_snapshot();
        let revision = app.font.project.document_revision();
        assert!(!app.can_overview_history_step(false));
        app.dispatch(crate::application::command::AppAction::Undo);
        assert_eq!(app.font.project.document_snapshot(), before);
        assert_eq!(app.font.project.document_revision(), revision);
        assert_eq!(app.history_step_count(false), 1);
        assert!(app.history_step_count(true) == 0);
    }

    #[test]
    fn stale_inactive_command_group_never_falls_through_to_an_older_editor_edit() {
        let mut app = two_source_workspace([mask_font(false), mask_font(true)]);
        app.open_glyph(app.font.index_of("A").unwrap());
        app.set_advance_from_buf("650".into());
        app.dispatch(crate::application::command::AppAction::BakeMasks);
        assert_eq!(app.history_step_count(false), 2);
        let source = app.font.project.source_id(1).unwrap();
        let layer = app
            .font
            .project
            .document_source(source)
            .unwrap()
            .default_layer();
        app.font
            .project
            .edit_document_layer("A", &layer, |draft| {
                draft.set_width(777.0)?;
                Ok(())
            })
            .unwrap();
        let before = app.font.project.document_snapshot();
        assert!(!app.can_editor_history_step(false));
        app.dispatch(crate::application::command::AppAction::Undo);
        assert_eq!(app.font.project.document_snapshot(), before);
        assert_eq!(app.history_step_count(false), 2);
        assert!(app.history_step_count(true) == 0);
    }

    fn command_history_workspace() -> Workspace {
        let fonts = [(), ()].map(|()| {
            let mut font = norad::Font::new();
            font.default_layer_mut()
                .insert_glyph(rectangle("n", 50.0, 450.0));
            let mut glyph = rectangle("A", 0.0, 400.0);
            runebender::formats::metadata::metrics_keys::write_metrics_key(
                &mut glyph, true, "=n+10",
            );
            runebender::formats::metadata::metrics_keys::write_metrics_key(&mut glyph, false, "=n");
            font.default_layer_mut().insert_glyph(glyph);
            font.default_layer_mut()
                .insert_glyph(rectangle("B", 0.0, 400.0));
            font
        });
        two_source_workspace(fonts)
    }

    #[test]
    fn overview_replays_other_glyph_layer_and_structure_history_without_losing_redo() {
        for structure in [false, true] {
            let mut app = command_history_workspace();
            app.open_glyph(app.font.index_of("A").unwrap());
            let before = app.font.project.document_snapshot();
            if structure {
                app.send_to_background();
            } else {
                app.set_advance_from_buf("650".into());
            }
            let after = app.font.project.document_snapshot();
            assert_ne!(before, after);
            assert_eq!(app.history_step_count(false), 1);
            app.new_tab();
            app.open_glyph(app.font.index_of("B").unwrap());
            let unrelated = app.session.clone();
            app.mode = Mode::Overview;
            app.selected = app.font.index_of("A");
            assert!(app.can_overview_history_step(false));
            app.dispatch(crate::application::command::AppAction::Undo);
            assert_eq!(app.font.project.document_snapshot(), before);
            assert!(app.history_step_count(false) == 0);
            assert_eq!(app.history_step_count(true), 1);
            assert!(Arc::ptr_eq(&app.session, &unrelated));
            assert_eq!(app.tabs[0].session.advance(), 500.0);
            assert!(app.can_overview_history_step(true));
            app.dispatch(crate::application::command::AppAction::Redo);
            assert_eq!(app.font.project.document_snapshot(), after);
            assert_eq!(app.history_step_count(false), 1);
            assert!(app.history_step_count(true) == 0);
            assert!(Arc::ptr_eq(&app.session, &unrelated));
        }
    }

    #[test]
    fn contextual_groups_outside_the_selected_glyph_do_not_block_overview_history() {
        use runebender::font::history::HistoryDirection;
        use runebender::font::project::EditHistoryGroupState;

        for stale in [false, true] {
            let mut app = command_history_workspace();
            app.selected = app.font.index_of("B");
            app.overview_set_advance("650".into());
            let address = app.font.active_layer_address("A").unwrap();
            let mut transaction = app
                .font
                .project
                .begin_document_layer_transaction(&address)
                .unwrap();
            transaction.draft_mut().set_width(700.0).unwrap();
            let (group, change) = app
                .font
                .project
                .commit_document_layer_group("contextual agent edit", vec![transaction])
                .unwrap()
                .unwrap();
            app.record_document_group(group, &change, DocumentGroupScope::Contextual);
            if stale {
                app.font
                    .project
                    .edit_document_layer("A", &address.layer, |draft| {
                        draft.set_width(800.0)?;
                        Ok(())
                    })
                    .unwrap();
            }
            assert!(app.can_overview_history_step(false));
            app.dispatch(crate::application::command::AppAction::Undo);
            assert_eq!(
                app.font.glyphs[app.font.index_of("B").unwrap()].advance,
                500.0
            );
            assert_eq!(
                app.font.project.document_edit_history_group_state(group),
                Some(EditHistoryGroupState::Applied)
            );
            assert!(app.can_overview_history_step(true));
            app.dispatch(crate::application::command::AppAction::Redo);
            assert_eq!(
                app.font.glyphs[app.font.index_of("B").unwrap()].advance,
                650.0
            );
            app.selected = app.font.index_of("A");
            if stale {
                let before = app.font.project.document_snapshot();
                assert!(!app.can_overview_history_step(false));
                app.dispatch(crate::application::command::AppAction::Undo);
                assert_eq!(app.font.project.document_snapshot(), before);
                assert!(
                    app.font
                        .project
                        .check_document_edit_history_group(group, HistoryDirection::Undo)
                        .is_err()
                );
            } else {
                assert!(app.can_overview_history_step(false));
                app.dispatch(crate::application::command::AppAction::Undo);
                assert_eq!(
                    app.font.project.document_edit_history_group_state(group),
                    Some(EditHistoryGroupState::Undone)
                );
            }
        }
    }

    #[test]
    fn editor_orders_newer_overview_edits_before_older_command_groups() {
        let mut app = command_history_workspace();
        app.selected = app.font.index_of("A");
        let before = app.font.project.document_snapshot();
        app.dispatch(crate::application::command::AppAction::UpdateMetrics);
        let metrics = app.font.project.document_snapshot();
        app.overview_set_advance("700".into());
        let advance = app.font.project.document_snapshot();
        app.open_glyph(app.font.index_of("A").unwrap());
        for (action, expected) in [
            (crate::application::command::AppAction::Undo, &metrics),
            (crate::application::command::AppAction::Undo, &before),
            (crate::application::command::AppAction::Redo, &metrics),
            (crate::application::command::AppAction::Redo, &advance),
        ] {
            assert!(
                app.can_editor_history_step(action == crate::application::command::AppAction::Redo)
            );
            app.dispatch(action);
            assert_eq!(&app.font.project.document_snapshot(), expected);
            assert_eq!(
                app.session.advance(),
                app.font.glyphs[app.font.index_of("A").unwrap()].advance
            );
        }
    }

    #[test]
    fn new_command_group_discards_old_layer_redo_after_its_own_redo_is_invalidated() {
        use runebender::font::history::HistoryDirection;

        let mut app = command_history_workspace();
        app.open_glyph(app.font.index_of("A").unwrap());
        app.set_advance_from_buf("600".into());
        app.dispatch(crate::application::command::AppAction::Undo);
        let address = app.font.active_layer_address("A").unwrap();
        assert_eq!(
            app.font
                .project
                .document_layer_history_depth(&address, HistoryDirection::Redo),
            1
        );
        app.dispatch(crate::application::command::AppAction::UpdateMetrics);
        assert_eq!(
            app.font
                .project
                .document_layer_history_depth(&address, HistoryDirection::Redo),
            0
        );
        assert_eq!(
            app.font
                .project
                .document_layer_history_depth(&address, HistoryDirection::Undo),
            0
        );
        app.dispatch(crate::application::command::AppAction::Undo);
        app.open_glyph(app.font.index_of("B").unwrap());
        app.set_advance_from_buf("650".into());
        assert!(app.history_step_count(true) == 0);
        app.open_glyph(app.font.index_of("A").unwrap());
        let before_redo = app.font.project.document_snapshot();
        assert!(!app.can_editor_history_step(true));
        app.dispatch(crate::application::command::AppAction::Redo);
        assert_eq!(app.font.project.document_snapshot(), before_redo);
    }

    #[test]
    fn kerning_hygiene_commands_compress_redundant_and_purge_safe_zeros_with_undo() {
        use runebender::font::canonical_metadata::{KerningParticipant, KerningSide};

        let mut app = Workspace::untitled().expect("untitled workspace opens");
        let source = app
            .font
            .project
            .source_id(app.font.active())
            .expect("active source exists");
        let mut metadata = app
            .font
            .project
            .document_font_metadata(source)
            .cloned()
            .expect("active source has metadata");
        metadata
            .set_kerning_group("A", KerningSide::First, Some("A"))
            .expect("set A kern1 group");
        metadata
            .set_kerning_group("Aacute", KerningSide::First, Some("A"))
            .expect("set Aacute kern1 group");
        metadata
            .set_kerning_group("V", KerningSide::Second, Some("V"))
            .expect("set V kern2 group");
        metadata
            .set_kerning_group("W", KerningSide::Second, Some("V"))
            .expect("set W kern2 group");

        let g_a = KerningParticipant::group(KerningSide::First, "A").expect("group A");
        let g_v = KerningParticipant::group(KerningSide::Second, "V").expect("group V");
        let a = KerningParticipant::glyph("A").expect("glyph A");
        let aacute = KerningParticipant::glyph("Aacute").expect("glyph Aacute");
        let v = KerningParticipant::glyph("V").expect("glyph V");
        let w = KerningParticipant::glyph("W").expect("glyph W");
        let t = KerningParticipant::glyph("T").expect("glyph T");
        let o = KerningParticipant::glyph("o").expect("glyph o");

        metadata
            .set_kerning_pair(g_a, g_v, Some(-60.0))
            .expect("insert group pair");
        metadata
            .set_kerning_pair(a.clone(), v.clone(), Some(-60.0))
            .expect("insert redundant glyph pair");
        metadata
            .set_kerning_pair(aacute, v, Some(-35.0))
            .expect("insert genuine exception pair");
        metadata
            .set_kerning_pair(a, w, Some(0.0))
            .expect("insert explicit zero exception pair");
        metadata
            .set_kerning_pair(t, o, Some(0.0))
            .expect("insert ungrouped zero pair");

        app.font
            .project
            .edit_document_source_metadata(source, |draft| {
                draft.set_font_metadata(metadata);
                Ok(())
            })
            .expect("install test kerning metadata");

        app.command_audit_kerning();
        let audit_note = app
            .inspector
            .kerning_audit_note
            .as_deref()
            .expect("audit sets inspector note");
        assert!(
            audit_note.contains("1 redundant") && audit_note.contains("1 zero"),
            "unexpected audit summary: {audit_note}"
        );

        app.command_compress_redundant_kerning();
        let raw = app.font.font_metadata().raw_kerning();
        assert!(
            !raw.get("A").is_some_and(|row| row.contains_key("V")),
            "redundant glyph pair (A, V) should be removed"
        );
        assert_eq!(
            raw.get("Aacute").and_then(|row| row.get("V")).copied(),
            Some(-35.0),
            "genuine exception (Aacute, V) must be preserved"
        );
        assert_eq!(
            app.font.font_metadata().resolved_kerning("A", "V"),
            Some(-60.0),
            "effective kerning for (A, V) must stay unchanged after compression"
        );

        app.undo_active_edit(false);
        assert_eq!(
            app.font
                .font_metadata()
                .raw_kerning()
                .get("A")
                .and_then(|row| row.get("V"))
                .copied(),
            Some(-60.0),
            "undo must restore the compressed redundant pair"
        );

        app.command_purge_zero_kerning();
        let raw = app.font.font_metadata().raw_kerning();
        assert!(
            !raw.get("T").is_some_and(|row| row.contains_key("o")),
            "ungrouped zero pair (T, o) should be purged"
        );
        assert_eq!(
            raw.get("A").and_then(|row| row.get("W")).copied(),
            Some(0.0),
            "zero exception (A, W) overriding a non-zero group pair must be preserved"
        );

        app.undo_active_edit(false);
        assert_eq!(
            app.font
                .font_metadata()
                .raw_kerning()
                .get("T")
                .and_then(|row| row.get("o"))
                .copied(),
            Some(0.0),
            "undo must restore the purged ungrouped zero pair"
        );

        let queue_len =
            runebender::analysis::kerning_audit::default_kerning_pair_queue(&app.font.project)
                .len();
        assert!(
            queue_len > 1,
            "untitled workspace should produce multiple queue pairs"
        );
        app.kerning_queue_step(-1);
        assert_eq!(
            app.inspector.kerning_queue_index,
            queue_len - 1,
            "stepping backward from 0 should wrap to the last pair"
        );
        app.kerning_queue_step(1);
        assert_eq!(
            app.inspector.kerning_queue_index, 0,
            "stepping forward from the last pair should wrap to 0"
        );
        app.kerning_queue_open_in_text();
        assert!(
            matches!(app.mode, Mode::Editor(_)),
            "opening a queue pair should enter Editor mode"
        );
        assert_eq!(
            app.tool,
            Tool::Text,
            "opening a queue pair should select Tool::Text"
        );
        assert_eq!(
            app.session.glyph_name, "A",
            "opening the first queue pair should open glyph A"
        );
        assert_eq!(
            app.initial_text, "HHAVHH",
            "opening the first queue pair should populate its spacing context"
        );
    }

    #[test]
    fn ensure_lilufo_extension_preserves_versioned_stems_and_existing_lilufo_suffixes() {
        use std::path::PathBuf;

        assert_eq!(
            ensure_lilufo_extension(PathBuf::from("/tmp/Specimen v1.0")),
            PathBuf::from("/tmp/Specimen v1.0.lilufo"),
            "version dots in stem must still append .lilufo"
        );
        assert_eq!(
            ensure_lilufo_extension(PathBuf::from("/tmp/Specimen")),
            PathBuf::from("/tmp/Specimen.lilufo"),
            "extensionless stem must append .lilufo"
        );
        assert_eq!(
            ensure_lilufo_extension(PathBuf::from("/tmp/Specimen.lilufo")),
            PathBuf::from("/tmp/Specimen.lilufo"),
            ".lilufo suffix must stay unchanged"
        );
        assert_eq!(
            ensure_lilufo_extension(PathBuf::from("/tmp/Specimen.LILUFO")),
            PathBuf::from("/tmp/Specimen.LILUFO"),
            "case-insensitive .lilufo suffix must stay unchanged"
        );
        assert_eq!(
            ensure_lilufo_extension(PathBuf::from("/tmp/Specimen.lilufo.json")),
            PathBuf::from("/tmp/Specimen.lilufo.json"),
            ".lilufo.json suffix must stay unchanged"
        );
        assert_eq!(
            ensure_lilufo_extension(PathBuf::from("/tmp/Specimen.lilufo.jsonl")),
            PathBuf::from("/tmp/Specimen.lilufo.jsonl"),
            ".lilufo.jsonl suffix must stay unchanged"
        );
    }
}

#[cfg(target_arch = "wasm32")]
impl Workspace {
    pub(crate) fn copy_selected_glyphs_as_text(&mut self) {
        self.note = "Clipboard is not available in this demo".into();
    }
}
