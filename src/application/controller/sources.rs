// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Source/layer authoring commands and refresh of source-dependent editor state.

use runebender::font::variable::{GlyphLayerAddress, LayerId};

use crate::application::state::workspace::{Mode, Workspace};

impl Workspace {
    /// Open an incompatible glyph directly from the Compare section and overlay its masters.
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

    /// Edit `layer` of the open glyph. The master's own layer clears the choice.
    pub(crate) fn edit_glyph_layer(&mut self, layer: &LayerId) {
        let glyph = self.session.glyph_name.clone();
        let master = self.font.glyph_layers(&glyph).first() == Some(layer);
        self.park();
        if master {
            self.font.edit_layers.remove(&glyph);
            self.inspector.layer_name_buf.clear();
        } else {
            self.font.edit_layers.insert(glyph, layer.clone());
            self.inspector.layer_name_buf.clone_from(&layer.name);
        }
        self.refresh_source_views();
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
    /// Whether the canvas is editing this layer.
    pub(crate) editing: bool,
    /// Whether its outline is drawn behind the layer being edited.
    pub(crate) visible: bool,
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
                self.record_document_group(
                    group,
                    &change,
                    crate::application::state::workspace::DocumentGroupScope::Contextual,
                );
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

    /// Current preview location normalized to Designspace axes (`-1.0..=1.0`).
    fn normalized_preview_location(&self) -> std::collections::HashMap<String, f64> {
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
                self.modified = true;
                self.refresh_source_views();
                self.note = "Updated axis avar mapping".into();
            }
            Ok(false) => {}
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
}

/// Format an axis's `(user, design)` `avar` pairs as `"400=400, 700=650"`.
pub(crate) fn format_axis_map(map: &[(f64, f64)]) -> String {
    map.iter()
        .map(|(u, d)| format!("{u}={d}"))
        .collect::<Vec<_>>()
        .join(", ")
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
        assert!(!app.collapsed.contains("Editor Layers"));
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
}
