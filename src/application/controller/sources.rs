// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Source/layer authoring commands and refresh of source-dependent editor state.

use runebender::font::variable::{GlyphLayerAddress, LayerId};

use crate::application::state::workspace::{DocumentGroupScope, Mode, Workspace};

impl Workspace {
    /// Open an incompatible glyph directly from the Compare section and overlay its masters.
    #[allow(
        dead_code,
        reason = "retained for Compare section navigation while inspector panels are reorganized"
    )]
    pub(crate) fn inspect_incompatible_glyph(&mut self, glyph: &str) {
        if self.font.project.glyph_compatibility(glyph) != Some(false) {
            return;
        }
        self.open_glyph_tab(glyph);
        if self.session.glyph_name == glyph && matches!(self.mode, Mode::Editor(_)) {
            self.collapsed.remove("Axes");
            if !self.show_all_masters {
                self.dispatch(crate::application::command::AppAction::ShowAllMasters);
            }
        }
    }

    /// Whether the selected point would put this contour's point types in the order of another master.
    pub(crate) fn selected_start_matches_master(&self) -> bool {
        use runebender::font::{LayerPointType, LayerShapeView};

        if self.session.selection.len() != 1
            || !self.on_active_master()
            || self.session.host.is_some()
            || self.editing_backup_layer()
        {
            return false;
        }
        let Some(layer) = self.session.current_layer() else {
            return false;
        };
        for (shape_index, shape) in layer.shapes().enumerate() {
            let LayerShapeView::Contour(contour) = shape else {
                continue;
            };
            if !contour.is_closed() {
                continue;
            }
            let Some(point_index) = contour.points().position(|p| {
                p.point_type() != LayerPointType::OffCurve
                    && self.session.selection.contains(&p.id())
            }) else {
                continue;
            };
            if point_index == 0 {
                return false;
            }
            let roles: Vec<_> = contour.points().map(|p| p.point_type()).collect();
            return self.font.project.document_sources().any(|source| {
                let Some(LayerShapeView::Contour(other)) = self
                    .font
                    .project
                    .document_layer(&self.session.glyph_name, &source.default_layer())
                    .and_then(|layer| layer.shapes().nth(shape_index))
                else {
                    return false;
                };
                other.is_closed()
                    && other.is_hyper() == contour.is_hyper()
                    && !roles
                        .iter()
                        .copied()
                        .eq(other.points().map(|p| p.point_type()))
                    && roles[point_index..]
                        .iter()
                        .chain(&roles[..point_index])
                        .copied()
                        .eq(other.points().map(|p| p.point_type()))
            });
        }
        false
    }

    /// The Layers panel's rows for the open glyph: the master's own layer, then its other
    /// layers.
    pub(crate) fn glyph_layer_rows(&self) -> Vec<GlyphLayerRow> {
        let glyph = &self.session.glyph_name;
        let editing = self
            .font
            .active_layer_address(glyph)
            .map(|address| address.layer);
        self.font
            .glyph_layers(glyph)
            .into_iter()
            .enumerate()
            .map(|(index, layer)| GlyphLayerRow {
                name: if index == 0 {
                    self.font.master_names()[self.font.active()].to_string()
                } else {
                    layer.name.clone()
                },
                master: index == 0,
                brace: self.is_brace_layer(&layer),
                editing: editing.as_ref() == Some(&layer),
                visible: self.visible_layers.contains(&GlyphLayerAddress {
                    glyph: glyph.clone(),
                    layer: layer.clone(),
                }),
                layer,
            })
            .collect()
    }

    /// Outlines of the open glyph's layers whose eye is on, except the layer being edited.
    pub(crate) fn visible_layer_outlines(&self) -> Vec<std::sync::Arc<kurbo::BezPath>> {
        let glyph = &self.session.glyph_name;
        self.glyph_layer_rows()
            .into_iter()
            .filter(|row| row.visible && !row.editing)
            .filter_map(|row| self.font.layer_outline(glyph, &row.layer))
            .collect()
    }

    /// Edit `layer` of the open glyph.
    /// The master's own layer clears the choice.
    pub(crate) fn edit_glyph_layer(&mut self, layer: &LayerId) {
        let glyph = self.session.glyph_name.clone();
        let brace_target = self.sparse_source_location_values(layer);
        self.park();
        if let Some(owner_index) = self.font.project.source_index(layer.source)
            && owner_index != self.font.active()
        {
            self.font.set_active(owner_index);
        }
        let master = self.font.glyph_layers(&glyph).first() == Some(layer);
        if master {
            self.font.edit_layers.remove(&glyph);
            self.inspector.layer_name_buf.clear();
        } else {
            self.font.edit_layers.insert(glyph, layer.clone());
            self.inspector.layer_name_buf.clone_from(&layer.name);
        }
        self.refresh_source_views();
        if let Some((user_values, normalized)) = brace_target {
            self.axis_values = user_values;
            self.font.project.set_preview_location(normalized);
            self.axis_preview.reset();
        }
    }

    /// Rename the backup layer being edited to the name typed in the Layers panel.
    pub(crate) fn rename_glyph_layer(&mut self, name: &str) {
        let glyph = self.session.glyph_name.clone();
        let Some(layer) = self
            .font
            .active_layer_address(&glyph)
            .map(|address| address.layer)
        else {
            return;
        };
        if self.is_brace_layer(&layer) {
            self.note = "Brace layers keep their Designspace layer name".into();
            return;
        }
        let name = name.trim();
        if name == layer.name {
            return;
        }
        self.park();
        match self.font.project.rename_glyph_layer(&glyph, &layer, name) {
            Ok(renamed) => {
                let old = GlyphLayerAddress {
                    glyph: glyph.clone(),
                    layer,
                };
                let new = GlyphLayerAddress {
                    glyph: glyph.clone(),
                    layer: renamed.clone(),
                };
                if self.visible_layers.remove(&old) {
                    self.visible_layers.insert(new);
                }
                self.font.edit_layers.insert(glyph.clone(), renamed.clone());
                self.inspector.layer_name_buf.clone_from(&renamed.name);
                // The renamed layer starts a new edit history, at depth 0.
                self.font
                    .project
                    .name_latest_document_history_group("layer rename");
                self.refresh_source_views();
                self.modified = true;
                self.note = format!("Renamed the layer to {}", renamed.name);
            }
            Err(error) => self.note = error,
        }
    }

    /// Show or hide a layer of the open glyph behind the layer being edited.
    pub(crate) fn toggle_glyph_layer_visible(&mut self, layer: &LayerId) {
        let address = GlyphLayerAddress {
            glyph: self.session.glyph_name.clone(),
            layer: layer.clone(),
        };
        if !self.visible_layers.remove(&address) {
            self.visible_layers.insert(address);
        }
    }

    /// Copy the layer being edited into a new layer named with the date and time, as the plus
    /// button of the Glyphs Layers panel does. The copy is visible and the edited layer stays.
    pub(crate) fn duplicate_glyph_layer(&mut self) {
        let glyph = self.session.glyph_name.clone();
        let Some(from) = self
            .font
            .active_layer_address(&glyph)
            .map(|address| address.layer)
        else {
            return;
        };
        let stamp = backup_layer_name();
        let mut name = stamp.clone();
        let mut count = 2;
        while self
            .font
            .project
            .document_layer(
                &glyph,
                &LayerId {
                    source: from.source,
                    name: name.clone(),
                },
            )
            .is_some()
        {
            name = format!("{stamp} ({count})");
            count += 1;
        }
        self.park();
        match self.font.project.add_glyph_layer(&glyph, &from, &name) {
            Ok(layer) => {
                self.font
                    .project
                    .name_latest_document_history_group("new layer");
                self.visible_layers
                    .insert(GlyphLayerAddress { glyph, layer });
                self.refresh_source_views();
                self.modified = true;
                self.note = format!("Copied the layer to {name}");
            }
            Err(error) => self.note = error,
        }
    }

    /// Delete the layer being edited, when it is not the master's own layer, and return to the
    /// master layer.
    pub(crate) fn remove_glyph_layer(&mut self) {
        let glyph = self.session.glyph_name.clone();
        let Some(layer) = self
            .font
            .active_layer_address(&glyph)
            .map(|address| address.layer)
        else {
            return;
        };
        if self.font.glyph_layers(&glyph).first() == Some(&layer) {
            self.note = "A master layer cannot be deleted; select a backup layer".into();
            return;
        }
        if self.is_brace_layer(&layer) {
            self.remove_brace_layer(&layer);
            return;
        }
        self.park();
        self.font.edit_layers.remove(&glyph);
        // Undo reaches this entry from the master layer, where the deletion leaves the editor.
        // One source change removes the layer and its folder when no other glyph uses it.
        match self.font.project.delete_glyph_layer(&glyph, &layer) {
            Ok(()) => {
                self.font
                    .project
                    .name_latest_document_history_group("layer deletion");
                self.visible_layers.remove(&GlyphLayerAddress {
                    glyph,
                    layer: layer.clone(),
                });
                self.modified = true;
                self.note = format!("Deleted layer {}", layer.name);
            }
            Err(error) => self.note = error,
        }
        self.refresh_source_views();
    }
}

/// One row of the Layers panel.
pub(crate) struct GlyphLayerRow {
    /// The layer's address within the active source.
    pub(crate) layer: LayerId,
    /// The master's name for its own layer, else the layer's name.
    pub(crate) name: String,
    /// Whether this is the master's own layer, which exports and cannot be deleted.
    pub(crate) master: bool,
    /// Whether this layer is registered as a Designspace sparse (brace) source.
    pub(crate) brace: bool,
    /// Whether the canvas is editing this layer.
    pub(crate) editing: bool,
    /// Whether its outline is drawn behind the layer being edited.
    pub(crate) visible: bool,
}

/// One registered brace (sparse) layer row for the open glyph.
pub(crate) struct GlyphBraceLayerRow {
    /// The sparse layer's stable identity.
    pub(crate) layer: LayerId,
    /// The layer name, such as `{wght=550}`.
    pub(crate) name: String,
    /// Formatted user-space axis coordinates for display.
    pub(crate) coords: String,
    /// Whether the canvas is currently editing this brace layer.
    pub(crate) editing: bool,
}

/// A name for a new backup layer: the local date and time, as Glyphs names its backup layers.
/// Falls back to "Backup" where the `date` command is unavailable.
fn backup_layer_name() -> String {
    #[cfg(all(unix, not(target_arch = "wasm32")))]
    if let Ok(output) = std::process::Command::new("date")
        .arg("+%b %-d, %y at %H:%M")
        .output()
        && output.status.success()
        && let Ok(text) = String::from_utf8(output.stdout)
        && !text.trim().is_empty()
    {
        return text.trim().to_owned();
    }
    "Backup".to_owned()
}

impl Workspace {
    /// Make the backup layer being edited the master's drawing: the two layers swap their
    /// contours and widths, so the old master drawing stays in the backup layer. The editor
    /// moves to the master layer. One Undo swaps them back.
    pub(crate) fn use_glyph_layer_as_master(&mut self) {
        let glyph = self.session.glyph_name.clone();
        let Some(address) = self.font.active_layer_address(&glyph) else {
            return;
        };
        let Some(master) = self.font.glyph_layers(&glyph).into_iter().next() else {
            return;
        };
        if address.layer == master {
            self.note = "This is the master layer; select a backup layer".into();
            return;
        }
        self.park();
        match self.font.project.swap_document_layers(&address, &master) {
            Ok(Some((group, change))) => {
                self.record_document_group(group, &change, DocumentGroupScope::Contextual);
                self.modified = true;
                self.note = format!("{} is now the master drawing", address.layer.name);
                self.edit_glyph_layer(&master);
            }
            Ok(None) => self.note = "The layer already matches the master".into(),
            Err(error) => self.note = error,
        }
    }

    /// Whether the open glyph is being edited on a layer other than the master's own.
    pub(crate) fn editing_backup_layer(&self) -> bool {
        self.glyph_layer_rows()
            .iter()
            .any(|row| row.editing && !row.master)
    }

    /// Whether `layer` is registered as a sparse (brace) source in the Designspace.
    pub(crate) fn is_brace_layer(&self, layer: &LayerId) -> bool {
        self.font
            .project
            .document_designspace()
            .is_some_and(|ds| ds.sparse_sources().iter().any(|s| &s.layer == layer))
    }

    /// Whether the open glyph is currently editing a registered sparse (brace) layer.
    pub(crate) fn editing_brace_layer(&self) -> bool {
        self.font
            .active_layer_address(&self.session.glyph_name)
            .is_some_and(|address| self.is_brace_layer(&address.layer))
    }

    /// User-space and normalized axis coordinates for a registered sparse layer.
    fn sparse_source_location_values(
        &self,
        layer: &LayerId,
    ) -> Option<(Vec<f64>, std::collections::HashMap<String, f64>)> {
        let ds = self.font.project.document_designspace()?;
        let sparse = ds.sparse_sources().iter().find(|s| &s.layer == layer)?;
        let normalized = sparse.location.to_normalized(ds.axes()).ok()?;
        let user_values = self
            .font
            .axes
            .iter()
            .map(|axis| {
                let norm = normalized.get(&axis.name).copied().unwrap_or(0.0);
                axis.normalized_to_user(norm)
            })
            .collect();
        Some((user_values, normalized))
    }

    /// Whether the open glyph is editing a brace layer at its exact Designspace coordinates.
    pub(crate) fn on_active_brace_layer(&self) -> bool {
        let Some(address) = self.font.active_layer_address(&self.session.glyph_name) else {
            return false;
        };
        let Some((_, target)) = self.sparse_source_location_values(&address.layer) else {
            return false;
        };
        self.font.axes.iter().enumerate().all(|(index, axis)| {
            let current = axis
                .user_to_normalized(self.axis_values.get(index).copied().unwrap_or(axis.default));
            let at = target.get(&axis.name).copied().unwrap_or(0.0);
            (current - at).abs() < 1e-6
        })
    }

    /// Whether the open glyph can be edited directly at the current axis coordinates.
    pub(crate) fn can_edit_at_current_location(&self) -> bool {
        self.on_active_master() || self.on_active_brace_layer()
    }

    /// Name of the active brace layer when the sliders sit on its Designspace location.
    pub(crate) fn active_brace_layer_name(&self) -> Option<String> {
        self.on_active_brace_layer()
            .then(|| self.font.active_layer_address(&self.session.glyph_name))
            .flatten()
            .map(|address| address.layer.name)
    }

    /// Format a slice of user-space axis values as `"wght=550, wdth=100"`.
    fn format_axis_values_label(&self, values: &[f64]) -> String {
        self.font
            .axes
            .iter()
            .enumerate()
            .map(|(index, axis)| {
                let value = values.get(index).copied().unwrap_or(axis.default);
                let rounded = value.round_ties_even();
                let clean = if rounded == 0.0 { 0.0 } else { rounded };
                format!("{}={clean:.0}", axis.tag)
            })
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// Format the current axis slider values as `"wght=550"` or `"wght=550, wdth=100"`.
    pub(crate) fn current_axis_coordinates_label(&self) -> String {
        self.format_axis_values_label(&self.axis_values)
    }

    /// Registered Designspace brace (sparse) layers that the open glyph participates in.
    pub(crate) fn glyph_brace_layers(&self) -> Vec<GlyphBraceLayerRow> {
        let Some(ds) = self.font.project.document_designspace() else {
            return Vec::new();
        };
        let glyph = &self.session.glyph_name;
        let editing = self
            .font
            .active_layer_address(glyph)
            .map(|address| address.layer);
        ds.sparse_sources()
            .iter()
            .filter(|sparse| {
                self.font
                    .project
                    .document_layer(glyph, &sparse.layer)
                    .is_some()
            })
            .filter_map(|sparse| {
                let normalized = sparse.location.to_normalized(ds.axes()).ok()?;
                let user_values: Vec<f64> = self
                    .font
                    .axes
                    .iter()
                    .map(|axis| {
                        let norm = normalized.get(&axis.name).copied().unwrap_or(0.0);
                        axis.normalized_to_user(norm)
                    })
                    .collect();
                Some(GlyphBraceLayerRow {
                    editing: editing.as_ref() == Some(&sparse.layer),
                    coords: self.format_axis_values_label(&user_values),
                    name: sparse.layer.name.clone(),
                    layer: sparse.layer.clone(),
                })
            })
            .collect()
    }

    /// Create or switch to a glyph-local brace layer seeded with the interpolated outline at the current off-master location.
    /// Switches the editor directly onto that brace layer so it is editable immediately.
    pub(crate) fn add_brace_layer_at_current_location(&mut self) {
        if self.font.project.document_designspace().is_none() || self.font.axes.is_empty() {
            self.note = "Brace layers require a variable Designspace".into();
            return;
        }
        let glyph = self.session.glyph_name.clone();
        if self.font.index_of(&glyph).is_none() {
            return;
        }
        if self.font.at_master_location(&self.axis_values) {
            self.note = "Move an axis slider between masters to add a brace layer".into();
            return;
        }
        let saved_axis_values = self.axis_values.clone();
        let location = self.normalized_preview_location();

        // Check whether a sparse source is already registered at this exact location.
        let existing_sparse = self.font.project.document_designspace().and_then(|ds| {
            ds.sparse_sources()
                .iter()
                .find(|sparse| {
                    sparse
                        .location
                        .to_normalized(ds.axes())
                        .ok()
                        .is_some_and(|loc| {
                            self.font.axes.iter().all(|axis| {
                                let a = location.get(&axis.name).copied().unwrap_or(0.0);
                                let b = loc.get(&axis.name).copied().unwrap_or(0.0);
                                (a - b).abs() < 1e-6
                            })
                        })
                })
                .map(|sparse| sparse.layer.clone())
        });

        if let Some(layer) = existing_sparse.as_ref()
            && self.font.project.document_layer(&glyph, layer).is_some()
        {
            self.edit_glyph_layer(layer);
            self.note = format!("Switched to brace layer {}", layer.name);
            return;
        }

        // Capture interpolated contours and advance width before modifying sparse sources.
        let interpolated_contours = self
            .font
            .project
            .interpolated_contours_at(&glyph, &location)
            .ok();
        self.font.project.set_preview_location(location.clone());
        let interpolated_width = self
            .font
            .project
            .interpolated_glyph(&glyph)
            .map(|(_, width)| width);

        let owner_source = existing_sparse
            .as_ref()
            .map(|layer| layer.source)
            .or_else(|| self.font.project.source_id(self.font.active()));
        let Some(owner_source) = owner_source else {
            return;
        };
        let Some(default_layer) = self
            .font
            .project
            .document_source(owner_source)
            .map(|source| source.default_layer())
        else {
            return;
        };

        let (layer_name, needs_register) = match existing_sparse {
            Some(layer) => (layer.name, false),
            None => {
                let base = format!("{{{}}}", self.format_axis_values_label(&saved_axis_values));
                let mut candidate = base.clone();
                let mut suffix = 2_usize;
                while self
                    .font
                    .project
                    .document_source_layer_names(owner_source)
                    .is_some_and(|names| names.contains(&candidate.as_str()))
                {
                    candidate = format!("{base} ({suffix})");
                    suffix += 1;
                }
                (candidate, true)
            }
        };

        self.park();
        let layer_id = match self
            .font
            .project
            .add_glyph_layer(&glyph, &default_layer, &layer_name)
        {
            Ok(layer) => layer,
            Err(error) => {
                self.note = format!("Add brace layer failed: {error}");
                return;
            }
        };
        if needs_register
            && let Err(error) = self.font.project.add_sparse_source(&layer_id, &location)
        {
            let _ = self.font.project.delete_glyph_layer(&glyph, &layer_id);
            self.note = format!("Add brace layer failed: {error}");
            return;
        }

        let address = GlyphLayerAddress {
            glyph: glyph.clone(),
            layer: layer_id.clone(),
        };
        if let Ok(mut tx) = self.font.project.begin_document_layer_transaction(&address)
            && seed_brace_layer_draft(
                tx.draft_mut(),
                interpolated_contours.as_deref(),
                interpolated_width,
            )
            .is_ok()
        {
            let _ = self.font.project.commit_document_layer_transaction(tx);
        }
        self.font
            .project
            .name_latest_document_history_group("add brace layer");

        if let Some(owner_index) = self.font.project.source_index(layer_id.source)
            && owner_index != self.font.active()
        {
            self.font.set_active(owner_index);
        }
        self.font
            .edit_layers
            .insert(glyph.clone(), layer_id.clone());
        self.inspector.layer_name_buf.clone_from(&layer_id.name);
        self.refresh_source_views();
        self.axis_values = saved_axis_values;
        self.font.project.set_preview_location(location);
        self.axis_preview.reset();
        self.modified = true;
        self.note = format!("Editing brace layer {} for {glyph}", layer_id.name);
    }

    /// Create or update a glyph-local brace layer with explicit contour, anchor, component,
    /// and advance geometry, switching the editor onto that brace layer.
    pub(crate) fn create_brace_layer_with_payload(
        &mut self,
        glyph: &str,
        location: &runebender::font::var_model::Location,
        saved_axis_values: &[f64],
        payload: BraceSeedPayload,
        history_label: &str,
    ) -> Result<LayerId, String> {
        if self.font.project.document_designspace().is_none() || self.font.axes.is_empty() {
            return Err("Brace layers require a variable Designspace".into());
        }
        if self.font.index_of(glyph).is_none() {
            return Err(format!("Glyph '{glyph}' does not exist"));
        }
        if self.font.at_master_location(saved_axis_values) {
            return Err("Move an axis slider between masters to add a brace layer".into());
        }

        let existing_sparse = self.font.project.document_designspace().and_then(|ds| {
            ds.sparse_sources()
                .iter()
                .find(|sparse| {
                    sparse
                        .location
                        .to_normalized(ds.axes())
                        .ok()
                        .is_some_and(|loc| {
                            self.font.axes.iter().all(|axis| {
                                let a = location.get(&axis.name).copied().unwrap_or(0.0);
                                let b = loc.get(&axis.name).copied().unwrap_or(0.0);
                                (a - b).abs() < 1e-6
                            })
                        })
                })
                .map(|sparse| sparse.layer.clone())
        });

        let layer_id = if let Some(layer) = existing_sparse.as_ref()
            && self.font.project.document_layer(glyph, layer).is_some()
        {
            self.park();
            let address = GlyphLayerAddress {
                glyph: glyph.to_owned(),
                layer: layer.clone(),
            };
            let mut tx = self
                .font
                .project
                .begin_document_layer_transaction(&address)
                .map_err(|error| error.to_string())?;
            apply_brace_seed_payload(tx.draft_mut(), &payload)
                .map_err(|error| error.to_string())?;
            let _ = self
                .font
                .project
                .commit_document_layer_transaction(tx)
                .map_err(|error| error.to_string())?;
            self.font
                .project
                .name_latest_document_history_group(history_label);
            layer.clone()
        } else {
            let owner_source = existing_sparse
                .as_ref()
                .map(|layer| layer.source)
                .or_else(|| self.font.project.source_id(self.font.active()))
                .ok_or_else(|| "No active source for brace layer".to_owned())?;
            let default_layer = self
                .font
                .project
                .document_source(owner_source)
                .map(|source| source.default_layer())
                .ok_or_else(|| "Missing default layer for brace layer".to_owned())?;

            let (layer_name, needs_register) = match existing_sparse {
                Some(layer) => (layer.name, false),
                None => {
                    let base = format!("{{{}}}", self.format_axis_values_label(saved_axis_values));
                    let mut candidate = base.clone();
                    let mut suffix = 2_usize;
                    while self
                        .font
                        .project
                        .document_source_layer_names(owner_source)
                        .is_some_and(|names| names.contains(&candidate.as_str()))
                    {
                        candidate = format!("{base} ({suffix})");
                        suffix += 1;
                    }
                    (candidate, true)
                }
            };

            self.park();
            let layer_id = self
                .font
                .project
                .add_glyph_layer(glyph, &default_layer, &layer_name)?;
            if needs_register
                && let Err(error) = self.font.project.add_sparse_source(&layer_id, location)
            {
                let _ = self.font.project.delete_glyph_layer(glyph, &layer_id);
                return Err(error);
            }

            let address = GlyphLayerAddress {
                glyph: glyph.to_owned(),
                layer: layer_id.clone(),
            };
            let mut tx = self
                .font
                .project
                .begin_document_layer_transaction(&address)
                .map_err(|error| error.to_string())?;
            apply_brace_seed_payload(tx.draft_mut(), &payload)
                .map_err(|error| error.to_string())?;
            let _ = self
                .font
                .project
                .commit_document_layer_transaction(tx)
                .map_err(|error| error.to_string())?;
            self.font
                .project
                .name_latest_document_history_group(history_label);
            layer_id
        };

        if let Some(owner_index) = self.font.project.source_index(layer_id.source)
            && owner_index != self.font.active()
        {
            self.font.set_active(owner_index);
        }
        self.font
            .edit_layers
            .insert(glyph.to_owned(), layer_id.clone());
        self.inspector.layer_name_buf.clone_from(&layer_id.name);
        self.refresh_source_views();
        self.axis_values = saved_axis_values.to_vec();
        self.font.project.set_preview_location(location.clone());
        self.axis_preview.reset();
        self.modified = true;
        Ok(layer_id)
    }

    /// Remove the active brace (sparse) layer from the open glyph and return to the master.
    pub(crate) fn remove_active_brace_layer(&mut self) {
        let glyph = self.session.glyph_name.clone();
        let Some(layer) = self
            .font
            .active_layer_address(&glyph)
            .map(|address| address.layer)
        else {
            return;
        };
        if !self.is_brace_layer(&layer) {
            self.note = "Select a brace layer to remove it".into();
            return;
        }
        self.remove_brace_layer(&layer);
    }

    /// Remove one registered brace (sparse) layer from the open glyph.
    pub(crate) fn remove_brace_layer(&mut self, layer: &LayerId) {
        let glyph = self.session.glyph_name.clone();
        if !self.is_brace_layer(layer) {
            self.note = "Selected layer is not a brace layer".into();
            return;
        }
        if self.font.project.document_layer(&glyph, layer).is_none() {
            return;
        }
        self.park();
        if self.font.edit_layers.get(&glyph) == Some(layer) {
            self.font.edit_layers.remove(&glyph);
            self.inspector.layer_name_buf.clear();
        }
        // Keep the layer container intact while the Designspace retains the sparse source entry.
        match self.font.project.remove_glyph_layer(&glyph, layer) {
            Ok(()) => {
                self.font
                    .project
                    .name_latest_document_history_group("remove brace layer");
                self.visible_layers.remove(&GlyphLayerAddress {
                    glyph,
                    layer: layer.clone(),
                });
                self.modified = true;
                self.note = format!("Removed brace layer {}", layer.name);
            }
            Err(error) => self.note = error,
        }
        self.refresh_source_views();
    }

    /// Add a full interpolated master at the current preview location.
    /// Synthesizes a unique style name when the Designspace panel's master name field is empty.
    pub(crate) fn add_master_at_preview(&mut self) {
        if !self.inspector.designspace.master_name_buf.trim().is_empty() {
            self.add_interpolated_master_here();
            return;
        }
        let Some(ds) = self.font.project.document_designspace() else {
            self.note = "Adding a master requires a Designspace".into();
            return;
        };
        let suffix: String = self
            .font
            .axes
            .iter()
            .enumerate()
            .map(|(index, axis)| {
                let value = self.axis_values.get(index).copied().unwrap_or(axis.default);
                let rounded = value.round_ties_even();
                let clean = if rounded == 0.0 { 0.0 } else { rounded };
                format!("{}{clean:.0}", axis.tag)
            })
            .collect::<Vec<_>>()
            .join("_");
        let base_name = if suffix.is_empty() {
            "Master".to_owned()
        } else {
            format!("Master {suffix}")
        };
        let mut name = base_name.clone();
        let mut filename = format!("{}.ufo", name.replace(' ', ""));
        let mut counter = 2_usize;
        while ds
            .sources()
            .iter()
            .any(|source| source.filename.eq_ignore_ascii_case(&filename))
        {
            name = format!("{base_name} {counter}");
            filename = format!("{}.ufo", name.replace(' ', ""));
            counter += 1;
        }
        let location = self.normalized_preview_location();
        self.park();
        match self
            .font
            .project
            .add_interpolated_source(&name, &filename, &location)
        {
            Ok(id) => {
                self.modified = true;
                self.refresh_source_views();
                if let Some(index) = self.font.project.source_index(id) {
                    self.set_master(index);
                }
                self.note = format!("Added interpolated master {name}");
            }
            Err(error) => self.note = format!("Add master failed: {error}"),
        }
    }

    /// Scale selected cubic handles to a fraction of their tangent-intersection maximum with undo.
    /// Fits every cubic segment on the active layer when nothing is selected.
    pub(crate) fn command_fit_curve(&mut self, fraction: f64) {
        if !matches!(self.mode, Mode::Editor(_)) || !self.can_edit_at_current_location() {
            return;
        }
        let Some(address) = self.session.canonical_address().cloned() else {
            return;
        };
        let selected: Vec<_> = self.session.selection.iter().copied().collect();
        let result = (|| {
            let mut tx = self
                .font
                .project
                .begin_document_layer_transaction(&address)
                .map_err(|error| error.to_string())?;
            let changed = tx
                .draft_mut()
                .fit_curve_handles(&selected, fraction)
                .map_err(|error| error.to_string())?;
            if !changed {
                return Ok(None);
            }
            self.font
                .project
                .commit_document_layer_group("fit curve", vec![tx])
                .map_err(|error| error.to_string())
        })();
        match result {
            Ok(Some((group, change))) => {
                self.record_document_group(group, &change, DocumentGroupScope::Contextual);
                self.refresh_open_glyph();
                self.note = format!("Fitted curve handles to {:.0}%", fraction * 100.0);
            }
            Ok(None) => {
                self.note = "No cubic handles changed".into();
            }
            Err(error) => {
                self.note = format!("Fit curve failed: {error}");
            }
        }
    }

    /// Open a closed contour at the selected on-curve point, or close an open contour, with undo.
    pub(crate) fn command_toggle_contour_open(&mut self) {
        if !matches!(self.mode, Mode::Editor(_)) || !self.can_edit_at_current_location() {
            return;
        }
        let Some(selected_point) = self.selected_single_on_curve_point() else {
            self.note = "Select one on-curve point to open or close its contour".into();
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
            let was_closed = tx
                .draft()
                .view()
                .contours()
                .find(|contour| contour.points().any(|p| p.id() == selected_point))
                .is_some_and(|contour| contour.is_closed());
            let changed = tx
                .draft_mut()
                .toggle_contour_open(selected_point)
                .map_err(|error| error.to_string())?;
            if !changed {
                return Ok(None);
            }
            self.font
                .project
                .commit_document_layer_group("toggle contour open", vec![tx])
                .map(|committed| committed.map(|(group, change)| (group, change, was_closed)))
                .map_err(|error| error.to_string())
        })();
        match result {
            Ok(Some((group, change, was_closed))) => {
                self.record_document_group(group, &change, DocumentGroupScope::Contextual);
                self.refresh_open_glyph();
                self.note = if was_closed {
                    "Opened contour"
                } else {
                    "Closed contour"
                }
                .into();
            }
            Ok(None) => {}
            Err(error) => {
                self.note = format!("Open / close contour failed: {error}");
            }
        }
    }

    /// Return the selected `PointId` when exactly one on-curve point is selected.
    fn selected_single_on_curve_point(&self) -> Option<runebender::font::PointId> {
        if self.session.selection.len() != 1 {
            return None;
        }
        let selected_id = *self.session.selection.iter().next()?;
        let layer = self.session.current_layer()?;
        layer
            .contours()
            .flat_map(|contour| contour.points())
            .find(|point| {
                point.id() == selected_id
                    && point.point_type() != runebender::font::LayerPointType::OffCurve
            })
            .map(|point| point.id())
    }

    /// Cycle tangent alignment (`Left`, `Right`, `Center`, `Unaligned`) on one attached corner component with undo.
    pub(crate) fn cycle_corner_component_alignment(&mut self, index: usize) {
        use runebender::font::model::corner_components::CornerAlignment;

        if !matches!(self.mode, Mode::Editor(_)) || !self.can_edit_at_current_location() {
            return;
        }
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
            let next = match item.alignment {
                CornerAlignment::Left => CornerAlignment::Right,
                CornerAlignment::Right => CornerAlignment::Center,
                CornerAlignment::Center => CornerAlignment::Unaligned,
                CornerAlignment::Unaligned => CornerAlignment::Left,
            };
            item.alignment = next;
            let name = item.name.clone();
            if !tx.draft_mut().set_corner_components(&items) {
                return Ok(None);
            }
            self.font
                .project
                .commit_document_layer_group("corner component alignment", vec![tx])
                .map(|committed| committed.map(|(group, change)| (group, change, name, next)))
                .map_err(|error| error.to_string())
        })();
        match result {
            Ok(Some((group, change, name, next))) => {
                self.record_document_group(group, &change, DocumentGroupScope::Contextual);
                self.refresh_open_glyph();
                let label = match next {
                    CornerAlignment::Left => "Left",
                    CornerAlignment::Right => "Right",
                    CornerAlignment::Center => "Center",
                    CornerAlignment::Unaligned => "Unaligned",
                };
                self.note = format!("Aligned {name} to {label}");
            }
            Ok(None) => {}
            Err(error) => {
                self.note = format!("Corner alignment failed: {error}");
            }
        }
    }

    /// Scale or mirror the selected component about its placed visual center with full undo.
    pub(crate) fn nudge_selected_component_scale(&mut self, sx: f64, sy: f64) {
        use kurbo::Shape as _;

        if !matches!(self.mode, Mode::Editor(_))
            || !self.can_edit_at_current_location()
            || !sx.is_finite()
            || !sy.is_finite()
            || sx == 0.0
            || sy == 0.0
        {
            return;
        }
        let Some(component_id) = self.session.selected_component else {
            return;
        };
        let Some(address) = self.session.canonical_address().cloned() else {
            return;
        };
        let pivot = self
            .session
            .selected_component_path()
            .filter(|path| !path.elements().is_empty())
            .map(|path| path.bounding_box().center());
        let Ok(mut transaction) = self.font.project.begin_document_layer_transaction(&address)
        else {
            self.note = "The active glyph layer changed before transforming the component".into();
            return;
        };
        let Some(current) = transaction
            .draft()
            .view()
            .components()
            .find(|component| component.id() == component_id)
            .map(|component| component.transform())
        else {
            return;
        };
        let scale = kurbo::Affine::scale_non_uniform(sx, sy);
        let next = match pivot {
            Some(center) => {
                let offset = center.to_vec2();
                kurbo::Affine::translate(offset)
                    * scale
                    * kurbo::Affine::translate(-offset)
                    * current
            }
            None => current * scale,
        };
        if transaction
            .draft_mut()
            .set_component_transform(component_id, next)
            != Ok(true)
        {
            return;
        }
        let Ok(runebender::font::project::DocumentEditOutcome::Changed { change, .. }) = self
            .font
            .project
            .commit_document_layer_transaction(transaction)
        else {
            self.note = "The active glyph layer changed before transforming the component".into();
            return;
        };
        self.refresh_changed_glyphs(&change);
        self.remember_layer_selection(
            "component transform",
            (Some(component_id), Some(component_id)),
        );
        let _ = self.reload_canonical_layer(&address);
        self.note = if sx == -1.0 && sy == 1.0 {
            "Flipped component horizontally"
        } else if sx == 1.0 && sy == -1.0 {
            "Flipped component vertically"
        } else {
            "Scaled component"
        }
        .into();
    }

    /// Reset the selected component's transform back to `Affine::IDENTITY` with full undo.
    pub(crate) fn reset_selected_component_transform(&mut self) {
        if !matches!(self.mode, Mode::Editor(_)) || !self.can_edit_at_current_location() {
            return;
        }
        let Some(component_id) = self.session.selected_component else {
            return;
        };
        let Some(address) = self.session.canonical_address().cloned() else {
            return;
        };
        let Ok(mut transaction) = self.font.project.begin_document_layer_transaction(&address)
        else {
            self.note = "The active glyph layer changed before resetting the component".into();
            return;
        };
        if transaction
            .draft_mut()
            .set_component_transform(component_id, kurbo::Affine::IDENTITY)
            != Ok(true)
        {
            return;
        }
        let Ok(runebender::font::project::DocumentEditOutcome::Changed { change, .. }) = self
            .font
            .project
            .commit_document_layer_transaction(transaction)
        else {
            self.note = "The active glyph layer changed before resetting the component".into();
            return;
        };
        self.refresh_changed_glyphs(&change);
        self.remember_layer_selection(
            "reset component transform",
            (Some(component_id), Some(component_id)),
        );
        let _ = self.reload_canonical_layer(&address);
        self.note = "Reset component transform".into();
    }

    /// Current preview location normalized to Designspace axes (`-1.0..=1.0`).
    pub(crate) fn normalized_preview_location(&self) -> std::collections::HashMap<String, f64> {
        let mut loc = std::collections::HashMap::new();
        for (index, axis) in self.font.axes.iter().enumerate() {
            let value = self.axis_values.get(index).copied().unwrap_or(axis.default);
            loc.insert(axis.name.clone(), axis.user_to_normalized(value));
        }
        loc
    }

    /// Add an interpolated master at the current preview location with full undo.
    pub(crate) fn add_interpolated_master_here(&mut self) {
        let name = self.inspector.designspace.master_name_buf.trim().to_owned();
        if name.is_empty() {
            self.note = "Enter a master name first".into();
            return;
        }
        let filename = format!("{}.ufo", name.replace(' ', ""));
        let location = self.normalized_preview_location();
        self.park();
        match self
            .font
            .project
            .add_interpolated_source(&name, &filename, &location)
        {
            Ok(id) => {
                self.inspector.designspace.master_name_buf.clear();
                self.modified = true;
                self.refresh_source_views();
                if let Some(index) = self.font.project.source_index(id) {
                    self.set_master(index);
                }
                self.note = format!("Added interpolated master {name}");
            }
            Err(error) => self.note = format!("Add master failed: {error}"),
        }
    }

    /// Reorder the active master up (`-1`) or down (`+1`) in the Designspace with full undo.
    pub(crate) fn move_active_master(&mut self, delta: isize) {
        let count = self.font.master_count();
        let active = self.font.active();
        let target = active.saturating_add_signed(delta);
        if target == active || target >= count {
            return;
        }
        let Some(id) = self.font.project.source_id(active) else {
            return;
        };
        self.park();
        match self.font.project.move_source(id, target) {
            Ok(true) => {
                self.modified = true;
                self.refresh_source_views();
                self.set_master(target);
                self.note = format!("Moved master to position {}", target + 1);
            }
            Ok(false) => {}
            Err(error) => self.note = format!("Move master failed: {error}"),
        }
    }

    /// Remove the active master from the Designspace (without deleting its UFO directory).
    pub(crate) fn remove_active_master(&mut self) {
        if self.font.master_count() <= 1 {
            self.note = "Cannot remove the only master".into();
            return;
        }
        let active = self.font.active();
        let Some(id) = self.font.project.source_id(active) else {
            return;
        };
        self.park();
        match self.font.project.remove_source(id) {
            Ok(()) => {
                self.modified = true;
                self.refresh_source_views();
                let next = active.min(self.font.master_count().saturating_sub(1));
                self.set_master(next);
                self.note = "Removed master from Designspace".into();
            }
            Err(error) => self.note = format!("Remove master failed: {error}"),
        }
    }

    /// Add a named instance at the current preview location with full undo.
    pub(crate) fn add_designspace_instance_here(&mut self) {
        let name = self
            .inspector
            .designspace
            .instance_name_buf
            .trim()
            .to_owned();
        if name.is_empty() {
            self.note = "Enter an instance style name first".into();
            return;
        }
        let location = self.normalized_preview_location();
        match self.font.project.add_instance(&name, &location) {
            Ok(_) => {
                self.inspector.designspace.instance_name_buf.clear();
                self.modified = true;
                self.note = format!("Added named instance {name}");
            }
            Err(error) => self.note = format!("Add instance failed: {error}"),
        }
    }

    /// Jump the live axis preview to a named instance's location.
    pub(crate) fn jump_to_designspace_instance(&mut self, index: usize) {
        let Some((_, location)) = self.font.project.instances().get(index).cloned() else {
            return;
        };
        let values: Vec<f64> = self
            .font
            .axes
            .iter()
            .map(|axis| {
                let norm = location.get(&axis.name).copied().unwrap_or(0.0);
                axis.normalized_to_user(norm)
            })
            .collect();
        self.axis_values = values;
        self.apply_axis_values(true, true);
    }

    /// Remove a named instance by stable identity with full undo.
    pub(crate) fn remove_designspace_instance(
        &mut self,
        id: runebender::font::model::designspace::InstanceId,
    ) {
        match self.font.project.remove_instance(id) {
            Ok(true) => {
                self.modified = true;
                self.note = "Removed named instance".into();
            }
            Ok(false) => {}
            Err(error) => self.note = format!("Remove instance failed: {error}"),
        }
    }

    /// Select which axis is being edited in the `avar` mapping field and sync its text buffer.
    pub(crate) fn select_designspace_map_axis(&mut self, index: usize) {
        self.inspector.designspace.axis_map_axis = index;
        self.inspector.designspace.axis_map_buf = self
            .font
            .project
            .document_designspace()
            .and_then(|ds| ds.axes().get(index))
            .map(|axis| format_axis_map(&axis.coordinates.map))
            .unwrap_or_default();
    }

    /// Parse and commit the `avar` mapping buffer (`user=design, ...`) for the selected axis.
    pub(crate) fn commit_designspace_axis_map(&mut self, text: String) {
        self.inspector.designspace.axis_map_buf = text.clone();
        let axis_index = self.inspector.designspace.axis_map_axis;
        let Some(axis_id) = self
            .font
            .project
            .document_designspace()
            .and_then(|ds| ds.axes().get(axis_index))
            .map(|axis| axis.id())
        else {
            return;
        };
        let map = match parse_axis_map(&text) {
            Ok(map) => map,
            Err(error) => {
                self.note = error;
                return;
            }
        };
        match self.font.project.set_axis_map(axis_id, map) {
            Ok(true) => {
                self.font.axes = self
                    .font
                    .project
                    .axes()
                    .iter()
                    .map(|axis| axis.user.clone())
                    .collect();
                self.modified = true;
                self.refresh_source_views();
                self.note = "Updated axis avar mapping".into();
            }
            Ok(false) => {}
            Err(error) => self.note = format!("Axis map failed: {error}"),
        }
    }

    /// Apply a named nonlinear `avar` curve preset to `axis_index` through the undoable map API.
    ///
    /// Supported presets are `"linear"` (clears the map), `"ease_in"` (5-point quadratic ease-in),
    /// `"ease_out"` (5-point quadratic ease-out), and `"s_curve"` (5-point smoothstep S-curve).
    pub(crate) fn apply_avar_preset(&mut self, axis_index: usize, preset: &str) {
        let Some((axis_id, axis_tag, min, max)) = self
            .font
            .project
            .document_designspace()
            .and_then(|ds| ds.axes().get(axis_index))
            .map(|axis| {
                (
                    axis.id(),
                    axis.coordinates.tag.clone(),
                    axis.coordinates.min,
                    axis.coordinates.max,
                )
            })
        else {
            return;
        };
        let Some(map) = avar_preset_map(min, max, preset) else {
            self.note = format!("Unknown avar preset '{preset}'");
            return;
        };
        self.inspector.designspace.axis_map_axis = axis_index;
        let formatted = format_axis_map(&map);
        match self.font.project.set_axis_map(axis_id, map) {
            Ok(true) => {
                self.inspector.designspace.axis_map_buf = formatted;
                self.font.axes = self
                    .font
                    .project
                    .axes()
                    .iter()
                    .map(|axis| axis.user.clone())
                    .collect();
                self.font
                    .project
                    .name_latest_document_history_group("avar preset");
                self.modified = true;
                self.refresh_source_views();
                self.note = format!("Applied {preset} avar preset to {axis_tag}");
            }
            Ok(false) => {
                self.inspector.designspace.axis_map_buf = formatted;
            }
            Err(error) => self.note = format!("Axis map failed: {error}"),
        }
    }

    /// Add a Designspace `<rule>` (bracket-layer conditional substitution) on the selected axis.
    pub(crate) fn add_designspace_rule(&mut self) {
        let axis_index = self.inspector.designspace.axis_map_axis;
        let Some(axis_id) = self
            .font
            .project
            .document_designspace()
            .and_then(|ds| ds.axes().get(axis_index))
            .map(|axis| axis.id())
        else {
            return;
        };
        let from = self.inspector.designspace.rule_from_buf.trim().to_owned();
        let to = self.inspector.designspace.rule_to_buf.trim().to_owned();
        let min_txt = self.inspector.designspace.rule_min_buf.trim().to_owned();
        let max_txt = self.inspector.designspace.rule_max_buf.trim().to_owned();
        let minimum = if min_txt.is_empty() {
            None
        } else if let Ok(v) = min_txt.parse::<f64>()
            && v.is_finite()
        {
            Some(v)
        } else {
            self.note = "Rule min must be a number".into();
            return;
        };
        let maximum = if max_txt.is_empty() {
            None
        } else if let Ok(v) = max_txt.parse::<f64>()
            && v.is_finite()
        {
            Some(v)
        } else {
            self.note = "Rule max must be a number".into();
            return;
        };
        let name = format!("{from} -> {to}");
        match self
            .font
            .project
            .add_rule(&name, axis_id, minimum, maximum, &from, &to)
        {
            Ok(_) => {
                self.inspector.designspace.rule_from_buf.clear();
                self.inspector.designspace.rule_to_buf.clear();
                self.modified = true;
                self.apply_axis_values(true, false);
                self.note = format!("Added bracket rule {name}");
            }
            Err(error) => self.note = format!("Add rule failed: {error}"),
        }
    }

    /// Remove a Designspace `<rule>` by stable identity with full undo.
    pub(crate) fn remove_designspace_rule(
        &mut self,
        id: runebender::font::model::designspace::RuleId,
    ) {
        match self.font.project.remove_rule(id) {
            Ok(true) => {
                self.modified = true;
                self.apply_axis_values(true, false);
                self.note = "Removed Designspace rule".into();
            }
            Ok(false) => {}
            Err(error) => self.note = format!("Remove rule failed: {error}"),
        }
    }

    /// Parse the Designspace cross-axis (`avar2`) input/output buffers and append a mapping with undo.
    pub(crate) fn add_cross_axis_mapping_from_bufs(&mut self) {
        let Some(axes) = self
            .font
            .project
            .document_designspace()
            .map(|ds| ds.axes().to_vec())
        else {
            self.note = "Cross-axis mappings require a Designspace".into();
            return;
        };
        let input =
            match parse_sparse_location(&self.inspector.designspace.cross_axis_input_buf, &axes) {
                Ok(location) => location,
                Err(error) => {
                    self.note = format!("Cross-axis input: {error}");
                    return;
                }
            };
        let output =
            match parse_sparse_location(&self.inspector.designspace.cross_axis_output_buf, &axes) {
                Ok(location) => location,
                Err(error) => {
                    self.note = format!("Cross-axis output: {error}");
                    return;
                }
            };
        let input_label = format_canonical_location(&input, &axes);
        let output_label = format_canonical_location(&output, &axes);
        match self
            .font
            .project
            .add_cross_axis_mapping(None, input, output)
        {
            Ok(_) => {
                self.inspector.designspace.cross_axis_input_buf.clear();
                self.inspector.designspace.cross_axis_output_buf.clear();
                self.font
                    .project
                    .name_latest_document_history_group("add cross-axis mapping");
                self.modified = true;
                self.apply_axis_values(true, false);
                self.note = format!("Added cross-axis mapping {input_label} → {output_label}");
            }
            Err(error) => self.note = format!("Add cross-axis mapping failed: {error}"),
        }
    }

    /// Remove one cross-axis (`avar2`) mapping by index with full undo.
    pub(crate) fn remove_cross_axis_mapping(&mut self, index: usize) {
        match self.font.project.remove_cross_axis_mapping(index) {
            Ok(true) => {
                self.font
                    .project
                    .name_latest_document_history_group("remove cross-axis mapping");
                self.modified = true;
                self.apply_axis_values(true, false);
                self.note = "Removed cross-axis mapping".into();
            }
            Ok(false) => {}
            Err(error) => self.note = format!("Remove cross-axis mapping failed: {error}"),
        }
    }
}

/// Geometry, anchors, components, and advance width copied into a newly created brace layer.
pub(crate) struct BraceSeedPayload {
    pub(crate) contours: Vec<runebender::font::PreviewContour>,
    pub(crate) anchors: Vec<(String, kurbo::Point)>,
    pub(crate) width: f64,
    pub(crate) component_transforms: Vec<kurbo::Affine>,
}

/// Apply contours, smoothness, anchors, component transforms, and advance width to a brace draft.
fn apply_brace_seed_payload(
    draft: &mut runebender::font::LayerEditDraft,
    payload: &BraceSeedPayload,
) -> Result<(), runebender::font::DocumentEditError> {
    seed_brace_layer_draft(draft, Some(&payload.contours), Some(payload.width))?;
    let smooth_updates: Vec<(runebender::font::PointId, bool)> = {
        let view = draft.view();
        let existing: Vec<_> = view.contours().collect();
        if existing.len() == payload.contours.len()
            && existing
                .iter()
                .zip(&payload.contours)
                .all(|(contour, target)| contour.points().count() == target.len())
        {
            existing
                .into_iter()
                .zip(&payload.contours)
                .flat_map(|(contour, target)| {
                    contour
                        .points()
                        .zip(target)
                        .filter(|(point, target_pt)| {
                            point.point_type() != runebender::font::LayerPointType::OffCurve
                                && point.is_smooth() != target_pt.smooth
                        })
                        .map(|(point, target_pt)| (point.id(), target_pt.smooth))
                        .collect::<Vec<_>>()
                })
                .collect()
        } else {
            Vec::new()
        }
    };
    for (point_id, smooth) in smooth_updates {
        let _ = draft.set_point_smooth(point_id, smooth)?;
    }

    let existing_anchors: Vec<(runebender::font::AnchorId, String)> = draft
        .view()
        .anchors()
        .map(|anchor| (anchor.id(), anchor.name().to_owned()))
        .collect();
    for (id, name) in &existing_anchors {
        if !payload.anchors.iter().any(|(target, _)| target == name) {
            let _ = draft.remove_anchor(*id)?;
        }
    }
    for (name, position) in &payload.anchors {
        if let Some((id, _)) = existing_anchors
            .iter()
            .find(|(_, existing)| existing == name)
        {
            let _ = draft.set_anchor_position(*id, *position)?;
        } else {
            let _ = draft.add_anchor(name.clone(), *position)?;
        }
    }

    let component_ids: Vec<runebender::font::ComponentId> = draft
        .view()
        .components()
        .map(|component| component.id())
        .collect();
    if component_ids.len() == payload.component_transforms.len() {
        for (id, transform) in component_ids.into_iter().zip(&payload.component_transforms) {
            let _ = draft.set_component_transform(id, *transform)?;
        }
    }
    Ok(())
}

/// Parse `"wght=700, wdth=75"` into a sparse `CanonicalLocation` in design coordinates.
pub(crate) fn parse_sparse_location(
    raw: &str,
    axes: &[runebender::font::model::designspace::CanonicalAxis],
) -> Result<runebender::font::model::designspace::CanonicalLocation, String> {
    use runebender::font::model::designspace::{CanonicalLocation, CoordinateValue};

    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Enter at least one axis=value coordinate".into());
    }
    let mut coordinates = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for entry in trimmed.split(',') {
        let part = entry.trim();
        if part.is_empty() {
            continue;
        }
        let Some((axis_key, value_str)) = part.split_once('=') else {
            return Err(format!("Expected axis=value pair, got '{part}'"));
        };
        let axis_key = axis_key.trim();
        let Some(axis) = axes.iter().find(|candidate| {
            candidate.coordinates.tag.eq_ignore_ascii_case(axis_key)
                || candidate.coordinates.name.eq_ignore_ascii_case(axis_key)
        }) else {
            return Err(format!("Unknown axis '{axis_key}'"));
        };
        if !seen.insert(axis.id()) {
            return Err(format!("Duplicate axis '{axis_key}'"));
        }
        let user_value = value_str
            .trim()
            .parse::<f64>()
            .map_err(|_| format!("Invalid coordinate '{value_str}'"))?;
        if !user_value.is_finite() {
            return Err("Location coordinates must be finite".into());
        }
        let design_value = axis.coordinates.user_to_design(user_value);
        if !design_value.is_finite() {
            return Err(format!("Non-finite design value for '{axis_key}'"));
        }
        coordinates.push((axis.id(), CoordinateValue::Design(design_value)));
    }
    if coordinates.is_empty() {
        return Err("Enter at least one axis=value coordinate".into());
    }
    Ok(CanonicalLocation::from_coordinates(coordinates))
}

/// Format a `CanonicalLocation` as compact user-space `"wght=700, wdth=75"`.
pub(crate) fn format_canonical_location(
    loc: &runebender::font::model::designspace::CanonicalLocation,
    axes: &[runebender::font::model::designspace::CanonicalAxis],
) -> String {
    use runebender::font::model::designspace::CoordinateValue;

    let format_number = |value: f64| {
        let rounded = value.round_ties_even();
        if (value - rounded).abs() < 1e-6 {
            let clean = if rounded == 0.0 { 0.0 } else { rounded };
            format!("{clean:.0}")
        } else {
            let text = format!("{value:.2}");
            text.trim_end_matches('0').trim_end_matches('.').to_owned()
        }
    };
    loc.coordinates()
        .iter()
        .map(|(axis_id, coord)| {
            if let Some(axis) = axes.iter().find(|candidate| candidate.id() == *axis_id) {
                let user = match *coord {
                    CoordinateValue::User(value) => value,
                    CoordinateValue::Design(value) => axis.coordinates.design_to_user(value),
                };
                format!("{}={}", axis.coordinates.tag, format_number(user))
            } else {
                let raw = match *coord {
                    CoordinateValue::User(value) | CoordinateValue::Design(value) => value,
                };
                format!("axis{}={}", axis_id.get(), format_number(raw))
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Seed a newly created brace layer draft with interpolated contours and advance width.
fn seed_brace_layer_draft(
    draft: &mut runebender::font::LayerEditDraft,
    interpolated_contours: Option<&[runebender::font::PreviewContour]>,
    interpolated_width: Option<f64>,
) -> Result<(), runebender::font::DocumentEditError> {
    if let Some(contours) = interpolated_contours {
        let matching_topology = {
            let view = draft.view();
            let existing: Vec<_> = view.contours().collect();
            existing.len() == contours.len()
                && existing.iter().zip(contours).all(|(contour, target)| {
                    let pts: Vec<_> = contour.points().collect();
                    pts.len() == target.len()
                        && pts
                            .iter()
                            .zip(target)
                            .all(|(point, target_pt)| point.point_type() == target_pt.point_type)
                })
        };
        if matching_topology {
            let updates: Vec<(runebender::font::PointId, kurbo::Point)> = draft
                .view()
                .contours()
                .zip(contours)
                .flat_map(|(contour, target)| {
                    contour
                        .points()
                        .zip(target)
                        .map(|(point, target_pt)| (point.id(), target_pt.position))
                        .collect::<Vec<_>>()
                })
                .collect();
            for (point_id, position) in updates {
                let _ = draft.set_point_position(point_id, position)?;
            }
        } else {
            let generated: Vec<runebender::font::generated::GeneratedContour> = contours
                .iter()
                .map(|contour| runebender::font::generated::GeneratedContour {
                    points: contour
                        .iter()
                        .map(|point| runebender::font::generated::GeneratedPoint {
                            position: point.position,
                            point_type: point.point_type,
                            smooth: point.smooth
                                && point.point_type != runebender::font::LayerPointType::OffCurve,
                        })
                        .collect(),
                })
                .collect();
            let _ = draft.replace_generated_contours(&generated)?;
        }
    }
    if let Some(width) = interpolated_width
        && width.is_finite()
    {
        let _ = draft.set_width(width)?;
    }
    Ok(())
}

/// Format an axis's `(user, design)` `avar` pairs as `"400=400, 700=650"`.
pub(crate) fn format_axis_map(map: &[(f64, f64)]) -> String {
    map.iter()
        .map(|(u, d)| format!("{u}={d}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Compute `(user, design)` `avar` knots across `[min..max]` for a named curve preset.
///
/// Returns `Some(Vec::new())` for `"linear"`, 5 monotonic knots for `"ease_in"`, `"ease_out"`,
/// and `"s_curve"`, or `None` when the preset name is unknown or the bounds are invalid.
pub(crate) fn avar_preset_map(min: f64, max: f64, preset: &str) -> Option<Vec<(f64, f64)>> {
    if !min.is_finite() || !max.is_finite() || max <= min {
        return None;
    }
    if preset == "linear" {
        return Some(Vec::new());
    }
    let curve: fn(f64) -> f64 = match preset {
        "ease_in" => |t| t * t,
        "ease_out" => |t| 1.0 - (1.0 - t) * (1.0 - t),
        "s_curve" => |t| t * t * (3.0 - 2.0 * t),
        _ => return None,
    };
    let span = max - min;
    let use_integers = (span >= 4.0 && min.fract() == 0.0 && max.fract() == 0.0) || span >= 8.0;
    let clean = |value: f64| if value == 0.0 { 0.0 } else { value };
    let round = |value: f64| {
        let rounded = if use_integers {
            value.round_ties_even()
        } else {
            (value * 100.0).round_ties_even() / 100.0
        };
        clean(rounded.clamp(min, max))
    };
    let mut pairs = Vec::with_capacity(5);
    for step in 0..=4_u32 {
        let t = f64::from(step) / 4.0;
        let (user, design) = if step == 0 {
            (clean(min), clean(min))
        } else if step == 4 {
            (clean(max), clean(max))
        } else {
            (round(min + t * span), round(min + curve(t) * span))
        };
        pairs.push((user, design));
    }
    Some(pairs)
}

/// Parse `"user=design, ..."` pairs into an `avar` axis map; empty string clears the map.
pub(crate) fn parse_axis_map(text: &str) -> Result<Vec<(f64, f64)>, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let mut pairs = Vec::new();
    for entry in trimmed.split(',') {
        let part = entry.trim();
        if part.is_empty() {
            continue;
        }
        let Some((u_str, d_str)) = part.split_once('=') else {
            return Err(format!("Expected user=design pair, got '{part}'"));
        };
        let u = u_str
            .trim()
            .parse::<f64>()
            .map_err(|_| format!("Invalid user coordinate '{u_str}'"))?;
        let d = d_str
            .trim()
            .parse::<f64>()
            .map_err(|_| format!("Invalid design coordinate '{d_str}'"))?;
        if !u.is_finite() || !d.is_finite() {
            return Err("Axis map coordinates must be finite".into());
        }
        pairs.push((u, d));
    }
    Ok(pairs)
}

#[cfg(test)]
mod layer_tests {
    use runebender::font::project::Project;

    use crate::application::state::font_model::FontModel;
    use crate::application::state::workspace::{Mode, Workspace};

    fn workspace(root: &std::path::Path) -> Workspace {
        let mut project = Project::new_font(root.join("Layers.ufo"));
        let layer = project
            .document_source(project.source_id(0).unwrap())
            .unwrap()
            .default_layer();
        project.add_document_glyph("A", 500.0, Some(0x41)).unwrap();
        project
            .edit_document_layer("A", &layer, |draft| {
                draft.add_shape_contour(kurbo::Rect::new(40.0, 0.0, 460.0, 700.0), false)?;
                Ok(())
            })
            .unwrap();
        let mut app = Workspace::from_model(FontModel::from_project(project)).unwrap();
        app.open_glyph(app.font.index_of("A").unwrap());
        assert!(matches!(app.mode, Mode::Editor(_)));
        app
    }

    #[test]
    fn comparing_master_anchors_keeps_the_editable_source_and_location() {
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/core/Core.designspace");
        let mut app = Workspace::open(&fixture).unwrap();
        app.open_glyph(app.font.index_of("A").unwrap());
        assert!(app.collapsed.contains("Editor Layers"));
        assert!(!app.collapsed.contains("Axes"));
        assert!(app.underlay().comparison_anchors.is_empty());

        app.reference_layers.insert(1);
        assert_eq!(
            app.underlay().comparison_anchors,
            [kurbo::Point::new(320.0, 720.0)]
        );
        assert_eq!(app.font.active(), 0);
        assert_eq!(app.axis_values, [400.0]);
        app.set_master(1);
        assert!(app.underlay().comparison_anchors.is_empty());
    }

    #[test]
    fn comparing_a_glyph_can_repair_a_rotated_master_and_undo_it() {
        use crate::application::command::AppAction;
        use runebender::font::LayerPointType::{Curve, Line, OffCurve};
        use runebender::font::generated::{GeneratedContour, GeneratedPoint};

        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/incompatible/Test.designspace");
        let mut project = Project::load(&path).unwrap();
        let layers: Vec<_> = project
            .document_sources()
            .map(|s| s.default_layer())
            .collect();
        let mut contour = GeneratedContour {
            points: [
                (0., 0., Line),
                (8., 0., OffCurve),
                (10., 2., OffCurve),
                (10., 5., Curve),
                (0., 10., Line),
            ]
            .map(|(x, y, point_type)| GeneratedPoint {
                position: (x, y).into(),
                point_type,
                smooth: false,
            })
            .to_vec(),
        };
        for layer in &layers {
            project
                .edit_document_layer("A", layer, |draft| {
                    draft.replace_generated_contours(std::slice::from_ref(&contour))?;
                    Ok(())
                })
                .unwrap();
            contour.points.rotate_left(3);
        }
        let mut app = Workspace::from_model(FontModel::from_project(project)).unwrap();
        app.collapsed.insert("Axes".into());
        app.inspect_incompatible_glyph("A");
        assert!(matches!(app.mode, Mode::Editor(_)));
        assert!(app.show_all_masters && !app.collapsed.contains("Axes"));
        assert!(
            app.font
                .incompatibility_detail("A")
                .unwrap()
                .contains("contour 0 point 0")
        );
        app.set_master(1);
        assert!(!app.selected_start_matches_master());
        // In the rotated contour the third point was the first point of the default master.
        let start = app
            .session
            .current_layer()
            .unwrap()
            .contours()
            .next()
            .unwrap()
            .points()
            .nth(2)
            .unwrap()
            .id();
        std::sync::Arc::make_mut(&mut app.session)
            .selection
            .insert(start);
        assert!(app.selected_start_matches_master());
        app.dispatch(AppAction::SetStartPoint);
        assert!(app.font.incompatibility_detail("A").is_none());
        app.dispatch(AppAction::Undo);
        assert!(app.font.incompatibility_detail("A").is_some());
    }

    #[test]
    fn undo_and_redo_restore_and_repeat_layer_additions_and_deletions() {
        use crate::application::command::AppAction;
        let root = std::env::temp_dir().join(format!(
            "runebender-layer-undo-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut app = workspace(&root);
        app.duplicate_glyph_layer();
        assert_eq!(app.glyph_layer_rows().len(), 2, "{}", app.note);
        let backup = app.glyph_layer_rows()[1].layer.clone();

        // Undo removes the new layer; Redo brings it back with its drawing.
        app.dispatch(AppAction::Undo);
        assert_eq!(app.glyph_layer_rows().len(), 1, "{}", app.note);
        assert!(app.visible_layer_outlines().is_empty());
        app.dispatch(AppAction::Redo);
        assert_eq!(app.glyph_layer_rows().len(), 2, "{}", app.note);

        // A deleted layer comes back with Undo, and the editor is on the master layer.
        app.edit_glyph_layer(&backup);
        app.remove_glyph_layer();
        assert_eq!(app.glyph_layer_rows().len(), 1, "{}", app.note);
        app.dispatch(AppAction::Undo);
        let rows = app.glyph_layer_rows();
        assert_eq!(rows.len(), 2, "{}", app.note);
        assert!(rows[0].editing);
        assert_eq!(
            app.font
                .project
                .document_layer("A", &backup)
                .unwrap()
                .contours()
                .count(),
            1
        );
    }

    #[test]
    fn a_backup_layer_is_copied_edited_alone_saved_and_deleted() {
        let root = std::env::temp_dir().join(format!(
            "runebender-layers-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let mut app = workspace(&root);
        let rows = app.glyph_layer_rows();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].master && rows[0].editing);

        // Plus copies the edited layer; the master stays the edited layer and the copy shows.
        app.duplicate_glyph_layer();
        let rows = app.glyph_layer_rows();
        assert_eq!(rows.len(), 2, "{}", app.note);
        assert!(rows[0].editing && !rows[1].editing && rows[1].visible);
        assert_eq!(app.visible_layer_outlines().len(), 1);
        let (master, backup) = (rows[0].layer.clone(), rows[1].layer.clone());

        // Clicking the backup edits it: the session and every edit address follow.
        app.edit_glyph_layer(&backup);
        let address = app.font.active_layer_address("A").unwrap();
        assert_eq!(address.layer, backup);
        assert_eq!(app.session.current_layer().unwrap().contours().count(), 1);
        assert!(app.editing_backup_layer());
        assert!(
            app.visible_layer_outlines().is_empty(),
            "the edited layer is not a ghost"
        );
        app.font
            .project
            .edit_document_layer("A", &backup, |draft| {
                draft.add_shape_contour(kurbo::Rect::new(100.0, 100.0, 200.0, 200.0), false)?;
                Ok(())
            })
            .unwrap();
        let contours = |app: &Workspace, layer| {
            app.font
                .project
                .document_layer("A", layer)
                .unwrap()
                .contours()
                .count()
        };
        assert_eq!(contours(&app, &backup), 2);
        assert_eq!(contours(&app, &master), 1, "the master is untouched");

        // The backup is an ordinary UFO layer on disk.
        assert!(app.save(), "{}", app.note);
        let saved = norad::Font::load(root.join("Layers.ufo")).unwrap();
        let layer = saved
            .layers
            .get(&backup.name)
            .expect("the backup layer is saved");
        assert_eq!(layer.get_glyph("A").unwrap().contours.len(), 2);
        assert_eq!(
            saved.default_layer().get_glyph("A").unwrap().contours.len(),
            1
        );

        // Minus deletes the edited backup and returns to the master; the master cannot go.
        app.remove_glyph_layer();
        let rows = app.glyph_layer_rows();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].editing);
        app.remove_glyph_layer();
        assert_eq!(app.glyph_layer_rows().len(), 1);
        assert!(app.save(), "{}", app.note);
        let saved = norad::Font::load(root.join("Layers.ufo")).unwrap();
        assert!(
            saved.layers.get(&backup.name).is_none(),
            "the empty layer folder is removed"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_backup_layer_is_renamed_with_its_drawing_and_eye_and_undo_restores_the_name() {
        use crate::application::command::AppAction;
        let root = std::env::temp_dir().join(format!(
            "runebender-layer-rename-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut app = workspace(&root);
        app.duplicate_glyph_layer();
        let backup = app.glyph_layer_rows()[1].layer.clone();
        app.edit_glyph_layer(&backup);
        assert_eq!(app.inspector.layer_name_buf, backup.name);

        app.rename_glyph_layer("  Narrow sketch ");
        let rows = app.glyph_layer_rows();
        assert_eq!(rows.len(), 2, "{}", app.note);
        assert_eq!(rows[1].name, "Narrow sketch");
        assert!(
            rows[1].editing && rows[1].visible,
            "the choice and the eye follow the name"
        );
        assert_eq!(app.session.current_layer().unwrap().contours().count(), 1);

        // Undo restores the old name.
        app.dispatch(AppAction::Undo);
        let names: Vec<_> = app
            .glyph_layer_rows()
            .into_iter()
            .map(|row| row.name)
            .collect();
        assert!(names.contains(&backup.name), "{names:?}: {}", app.note);
        assert!(!names.contains(&"Narrow sketch".to_owned()));
    }

    #[test]
    fn use_as_master_swaps_the_drawings_and_undo_swaps_them_back() {
        use crate::application::command::AppAction;
        let root = std::env::temp_dir().join(format!(
            "runebender-layer-master-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut app = workspace(&root);
        app.duplicate_glyph_layer();
        let rows = app.glyph_layer_rows();
        let (master, backup) = (rows[0].layer.clone(), rows[1].layer.clone());
        app.font
            .project
            .edit_document_layer("A", &backup, |draft| {
                draft.add_shape_contour(kurbo::Rect::new(100.0, 100.0, 200.0, 200.0), false)?;
                Ok(())
            })
            .unwrap();
        let contours = |app: &Workspace, layer| {
            app.font
                .project
                .document_layer("A", layer)
                .unwrap()
                .contours()
                .count()
        };

        app.edit_glyph_layer(&backup);
        app.use_glyph_layer_as_master();
        assert_eq!(contours(&app, &master), 2, "{}", app.note);
        assert_eq!(contours(&app, &backup), 1, "the old master drawing is kept");
        assert!(
            app.glyph_layer_rows()[0].editing,
            "the editor is on the master"
        );
        assert_eq!(app.session.current_layer().unwrap().contours().count(), 2);

        app.dispatch(AppAction::Undo);
        assert_eq!(contours(&app, &master), 1, "{}", app.note);
        assert_eq!(contours(&app, &backup), 2);
    }

    #[test]
    fn brace_layer_at_off_master_location_is_seeded_editable_and_removable() {
        use crate::application::command::AppAction;

        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/core/Core.designspace");
        let mut app = Workspace::open(&fixture).expect("core designspace opens");
        app.open_glyph(app.font.index_of("A").expect("glyph A exists"));

        app.set_axis(0, 550.0);
        assert!(
            !app.on_active_master(),
            "scrubbing to wght=550 leaves the active master"
        );
        assert!(
            !app.on_active_brace_layer(),
            "no brace layer exists at wght=550 yet"
        );
        assert!(
            !app.can_edit_at_current_location(),
            "off-master preview starts read-only"
        );

        app.add_brace_layer_at_current_location();
        assert!(
            app.on_active_brace_layer(),
            "editor switches onto the new brace layer: {}",
            app.note
        );
        assert!(
            app.can_edit_at_current_location(),
            "brace layer becomes directly editable at its coordinate"
        );
        assert_eq!(
            app.axis_values,
            [550.0],
            "axis slider stays pinned at wght=550"
        );

        let address = app
            .session
            .canonical_address()
            .expect("brace layer address is active")
            .clone();
        assert_eq!(
            address.layer.name, "{wght=550}",
            "brace layer carries its coordinate label"
        );
        let layer = app
            .session
            .current_layer()
            .expect("brace layer is loaded into the session");
        assert!(
            (layer.width() - 656.0).abs() < 1e-6,
            "brace layer width is interpolated midpoint (got {})",
            layer.width()
        );
        let first_pt = layer
            .contours()
            .next()
            .expect("contour exists")
            .points()
            .next()
            .expect("first point exists")
            .position();
        assert!(
            (first_pt.x - 48.0).abs() < 1e-6,
            "brace layer outline is seeded from interpolated midpoint (got {})",
            first_pt.x
        );
        assert_eq!(
            app.glyph_brace_layers().len(),
            1,
            "glyph reports its registered brace layer"
        );

        app.remove_active_brace_layer();
        assert!(
            !app.editing_brace_layer(),
            "removing the active brace layer returns to the master"
        );
        assert!(
            app.on_active_master(),
            "removing the brace layer snaps back onto the active master"
        );
        assert!(
            app.glyph_brace_layers().is_empty(),
            "removed brace layer no longer lists for the glyph"
        );

        app.dispatch(AppAction::Undo);
        assert_eq!(
            app.glyph_brace_layers().len(),
            1,
            "undo restores the removed brace layer: {}",
            app.note
        );
    }

    #[test]
    fn fit_curve_handles_adjusts_cubic_controls_with_undo() {
        use crate::application::command::AppAction;

        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/core/Core.designspace");
        let mut app = Workspace::open(&fixture).expect("core designspace opens");
        app.open_glyph(app.font.index_of("O").expect("glyph O exists"));

        let first_handle_x = |app: &Workspace| {
            app.session
                .current_layer()
                .expect("active layer")
                .contours()
                .next()
                .expect("outer contour")
                .points()
                .nth(1)
                .expect("first off-curve handle")
                .position()
                .x
        };
        let before = first_handle_x(&app);
        assert!(
            (before - 179.0).abs() < 1e-6,
            "fixture O starts with 55% cubic handle at x=179 (got {before})"
        );

        app.command_fit_curve(0.75);
        let fitted = first_handle_x(&app);
        assert!(
            (fitted - 128.0).abs() < 1e-6,
            "fitting to 75% moves the handle from 179 to 128 (got {fitted})"
        );

        app.dispatch(AppAction::Undo);
        let restored = first_handle_x(&app);
        assert!(
            (restored - before).abs() < 1e-6,
            "undo restores the original cubic handle (got {restored})"
        );
    }

    #[test]
    fn toggle_contour_open_opens_and_closes_contour_with_undo() {
        use crate::application::command::AppAction;

        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/core/Core.designspace");
        let mut app = Workspace::open(&fixture).expect("core designspace opens");
        app.open_glyph(app.font.index_of("A").expect("glyph A exists"));

        let is_closed = |app: &Workspace| {
            app.session
                .current_layer()
                .expect("active layer")
                .contours()
                .next()
                .expect("contour")
                .is_closed()
        };
        let first_id = app
            .session
            .current_layer()
            .expect("active layer")
            .contours()
            .next()
            .expect("contour")
            .points()
            .next()
            .expect("first point")
            .id();
        std::sync::Arc::make_mut(&mut app.session)
            .selection
            .insert(first_id);
        assert!(is_closed(&app), "fixture A starts closed");

        app.command_toggle_contour_open();
        assert!(!is_closed(&app), "toggle opens the closed contour");

        app.command_toggle_contour_open();
        assert!(is_closed(&app), "second toggle closes the open contour");

        app.dispatch(AppAction::Undo);
        assert!(!is_closed(&app), "first undo reopens the contour");

        app.dispatch(AppAction::Undo);
        assert!(
            is_closed(&app),
            "second undo restores the original closed contour"
        );
    }

    #[test]
    fn component_transform_scale_and_reset_support_undo() {
        use crate::application::command::AppAction;

        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/core/Core.designspace");
        let mut app = Workspace::open(&fixture).expect("core designspace opens");
        app.open_glyph(app.font.index_of("Agrave").expect("glyph Agrave exists"));
        assert!(
            std::sync::Arc::make_mut(&mut app.session).select_component(0),
            "first component selects"
        );

        let coeffs = |app: &Workspace| {
            let component_id = app.session.selected_component.expect("component selected");
            let address = app.session.canonical_address().expect("active address");
            app.font
                .project
                .document_layer(&address.glyph, &address.layer)
                .expect("layer")
                .components()
                .find(|c| c.id() == component_id)
                .expect("component")
                .transform()
                .as_coeffs()
        };
        assert_eq!(
            coeffs(&app),
            [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            "base component starts at identity"
        );

        app.nudge_selected_component_scale(-1.0, 1.0);
        let mirrored = coeffs(&app);
        assert!(
            (mirrored[0] + 1.0).abs() < 1e-6 && (mirrored[3] - 1.0).abs() < 1e-6,
            "horizontal flip negates x_scale while keeping y_scale (got {mirrored:?})"
        );
        assert!(
            (mirrored[4] - 640.0).abs() < 1e-6,
            "horizontal flip pivots about the placed component center (got {mirrored:?})"
        );

        app.reset_selected_component_transform();
        assert_eq!(
            coeffs(&app),
            [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            "reset restores identity transform"
        );

        app.dispatch(AppAction::Undo);
        assert_eq!(
            coeffs(&app),
            mirrored,
            "undo restores the mirrored component transform"
        );
    }

    #[test]
    fn corner_component_alignment_cycles_through_all_modes_with_undo() {
        use crate::application::command::AppAction;
        use runebender::font::model::corner_components::CornerAlignment;

        let root = std::env::temp_dir().join(format!(
            "runebender-corner-align-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system time")
                .as_nanos()
        ));
        let mut app = workspace(&root);
        let first_id = app
            .session
            .current_layer()
            .expect("layer")
            .contours()
            .next()
            .expect("contour")
            .points()
            .next()
            .expect("point")
            .id();
        std::sync::Arc::make_mut(&mut app.session)
            .selection
            .insert(first_id);
        app.attach_corner_component_to_selected("_corner.serif".into());

        let alignment = |app: &Workspace| {
            app.session
                .current_layer()
                .expect("layer")
                .corner_components()[0]
                .alignment
        };
        assert_eq!(
            alignment(&app),
            CornerAlignment::Left,
            "new corner component starts left-aligned"
        );
        for expected in [
            CornerAlignment::Right,
            CornerAlignment::Center,
            CornerAlignment::Unaligned,
            CornerAlignment::Left,
        ] {
            app.cycle_corner_component_alignment(0);
            assert_eq!(
                alignment(&app),
                expected,
                "cycling alignment advances to {expected:?}"
            );
        }
        app.dispatch(AppAction::Undo);
        assert_eq!(
            alignment(&app),
            CornerAlignment::Unaligned,
            "undo restores the previous alignment"
        );
    }

    #[test]
    fn avar_preset_writes_valid_monotonic_maps_and_clears_on_linear_with_undo() {
        use crate::application::command::AppAction;

        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/core/Core.designspace");
        let mut app = Workspace::open(&fixture).expect("core designspace opens");
        let axis_map = |app: &Workspace| {
            app.font
                .project
                .document_designspace()
                .expect("designspace present")
                .axes()[0]
                .coordinates
                .map
                .clone()
        };
        assert!(
            axis_map(&app).is_empty(),
            "core designspace starts with linear identity axis map"
        );

        let mut expected_maps = Vec::new();
        for preset in ["ease_in", "ease_out", "s_curve"] {
            app.apply_avar_preset(0, preset);
            let axis = &app
                .font
                .project
                .document_designspace()
                .expect("designspace present")
                .axes()[0]
                .coordinates;
            assert!(
                axis.validate().is_ok(),
                "{preset} preset produces a valid axis mapping"
            );
            assert_eq!(
                axis.map.len(),
                5,
                "{preset} preset produces 5 (user, design) knots"
            );
            assert_eq!(
                axis.map.first().copied(),
                Some((400.0, 400.0)),
                "{preset} pins minimum endpoint"
            );
            assert_eq!(
                axis.map.last().copied(),
                Some((700.0, 700.0)),
                "{preset} pins maximum endpoint"
            );
            for &(u, d) in &axis.map {
                assert_eq!(
                    u.fract(),
                    0.0,
                    "{preset} user knot {u} is a clean integer on [400..700]"
                );
                assert_eq!(
                    d.fract(),
                    0.0,
                    "{preset} design knot {d} is a clean integer on [400..700]"
                );
            }
            for pair in axis.map.windows(2) {
                assert!(
                    pair[0].0 < pair[1].0 && pair[0].1 <= pair[1].1,
                    "{preset} knots remain strictly increasing in input and monotonic in output: {:?}",
                    axis.map
                );
            }
            assert_eq!(
                app.inspector.designspace.axis_map_buf,
                super::format_axis_map(&axis.map),
                "{preset} syncs the inspector text buffer"
            );
            expected_maps.push(axis.map.clone());
        }

        // Verify the distinct curve shapes on [400..700]: ease_in bows down, ease_out bows up,
        // and s_curve bows down below midpoint and up above midpoint.
        assert!(
            expected_maps[0][2].1 < expected_maps[0][2].0,
            "ease_in compresses lighter weights below midpoint: {:?}",
            expected_maps[0]
        );
        assert!(
            expected_maps[1][2].1 > expected_maps[1][2].0,
            "ease_out expands lighter weights above midpoint: {:?}",
            expected_maps[1]
        );
        assert!(
            expected_maps[2][1].1 < expected_maps[2][1].0
                && expected_maps[2][2].1 == expected_maps[2][2].0
                && expected_maps[2][3].1 > expected_maps[2][3].0,
            "s_curve forms a symmetric smoothstep S-curve: {:?}",
            expected_maps[2]
        );

        app.apply_avar_preset(0, "unknown_curve");
        assert_eq!(
            axis_map(&app),
            expected_maps[2],
            "unknown preset leaves the active axis map untouched"
        );

        app.apply_avar_preset(0, "linear");
        assert!(
            axis_map(&app).is_empty(),
            "linear preset clears the avar map"
        );
        assert!(
            app.inspector.designspace.axis_map_buf.is_empty(),
            "linear preset clears the inspector text buffer"
        );

        app.dispatch(AppAction::Undo);
        assert_eq!(
            axis_map(&app),
            expected_maps[2],
            "first undo restores the s_curve map before linear clear"
        );

        app.dispatch(AppAction::Undo);
        assert_eq!(
            axis_map(&app),
            expected_maps[1],
            "second undo restores the ease_out map"
        );
    }

    #[test]
    fn cross_axis_mapping_parses_adds_and_removes_with_undo() {
        use crate::application::command::AppAction;
        use runebender::font::persistence::memory::designspace_from_str;
        use runebender::font::project::SourceInput;

        let raw = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/variable/TwoAxes.designspace"),
        )
        .expect("two-axis designspace fixture exists");
        let doc = designspace_from_str(&raw).expect("two-axis designspace parses");
        let project = Project::from_designspace(doc, |filename| {
            let x = match filename {
                "Regular.ufo" => 0.0,
                "Heavy.ufo" => 100.0,
                "Wide.ufo" => 50.0,
                _ => 200.0,
            };
            let mut font = norad::Font::new();
            font.font_info.style_name = Some(filename.trim_end_matches(".ufo").into());
            let mut glyph = norad::Glyph::new("A");
            glyph.width = 500.0 + x;
            font.default_layer_mut().insert_glyph(glyph.clone());
            if filename == "Regular.ufo" {
                font.layers
                    .new_layer("intermediate")
                    .unwrap()
                    .insert_glyph(glyph);
            }
            Ok(SourceInput::from_font(
                font,
                std::path::PathBuf::from(filename),
            ))
        })
        .expect("two-axis project builds");
        let mut app = Workspace::from_model(FontModel::from_project(project)).unwrap();

        app.inspector.designspace.cross_axis_input_buf = "opsz=12".into();
        app.inspector.designspace.cross_axis_output_buf = "wght=600".into();
        app.add_cross_axis_mapping_from_bufs();
        assert!(
            app.font
                .project
                .document_designspace()
                .expect("designspace")
                .cross_axis_mappings()
                .is_empty(),
            "unknown axis is rejected"
        );
        assert_eq!(
            app.inspector.designspace.cross_axis_input_buf, "opsz=12",
            "rejected input preserves the draft buffer"
        );

        app.inspector.designspace.cross_axis_input_buf = "wght=700, wdth=75".into();
        app.inspector.designspace.cross_axis_output_buf = "wght=600".into();
        app.add_cross_axis_mapping_from_bufs();

        assert!(
            app.inspector.designspace.cross_axis_input_buf.is_empty()
                && app.inspector.designspace.cross_axis_output_buf.is_empty(),
            "adding a cross-axis mapping clears both buffers: {}",
            app.note
        );
        let ds = app
            .font
            .project
            .document_designspace()
            .expect("designspace");
        assert_eq!(
            ds.cross_axis_mappings().len(),
            1,
            "one cross-axis mapping is recorded"
        );
        let mapping = &ds.cross_axis_mappings()[0];
        assert_eq!(
            super::format_canonical_location(&mapping.input, ds.axes()),
            "wght=700, wdth=75",
            "input location formats back to user coordinates"
        );
        assert_eq!(
            super::format_canonical_location(&mapping.output, ds.axes()),
            "wght=600",
            "output location formats back to user coordinates"
        );

        app.remove_cross_axis_mapping(0);
        assert!(
            app.font
                .project
                .document_designspace()
                .expect("designspace")
                .cross_axis_mappings()
                .is_empty(),
            "remove deletes the cross-axis mapping: {}",
            app.note
        );

        app.dispatch(AppAction::Undo);
        assert_eq!(
            app.font
                .project
                .document_designspace()
                .expect("designspace")
                .cross_axis_mappings()
                .len(),
            1,
            "undo restores the removed cross-axis mapping: {}",
            app.note
        );
    }
}
