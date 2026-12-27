// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The overview and the editor pane.

use crate::application::controller::features::text as text_tool;
use crate::application::state::workspace::Workspace;
use crate::application::views::modes;
use crate::application::views::modes::glyph_editor::editor;
use crate::application::views::modes::glyph_grid::{GridEvent, grid};
use std::sync::Arc;
use xilem::WidgetView;

pub(crate) fn overview(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    use xilem::core::one_of::Either;
    if app.list {
        return Either::A(modes::glyph_list::glyph_list(app));
    }
    let metrics = app.cell_metrics(app.cell_size);
    Either::B(
        grid(
            app.filtered_cells(),
            metrics,
            app.palette.clone(),
            app.selected,
            app.multi_selected.clone(),
            |app: &mut Workspace, ev| match ev {
                GridEvent::Selected { index, cmd, shift } => app.grid_pick(index, cmd, shift),
                GridEvent::Open(i) => app.open_glyph(i),
            },
        )
        .axis_preview(&app.axis_preview, app.font.project.document_revision())
        .specimen_theater(app.specimen_theater()),
    )
}

pub(super) fn width_reference(app: &Workspace) -> f64 {
    use runebender::analysis::thickness::WidthScale;
    app.view.thickness_reference.unwrap_or_else(|| {
        let project = &app.font.project;
        project
            .source_id(app.font.active())
            .map_or_else(
                || WidthScale::for_em(app.session.metrics.upm),
                |source| WidthScale::for_source(project, source),
            )
            .reference
    })
}

pub(crate) fn editor_pane(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let mut view = app.view;
    if view.thickness {
        view.thickness_reference = Some(width_reference(app));
    }
    let mut ghosts = app
        .font
        .reference_outlines(&app.session.glyph_name, &app.reference_layers);
    ghosts.extend(app.visible_layer_outlines());
    let ghosts = Arc::new(ghosts);
    let interp = if app.interpolation_is_active()
        || app.on_active_brace_layer()
        || app.off_master_editable()
    {
        None
    } else {
        app.interp_preview()
    };
    let groups = (
        app.font.kern_group(&app.session.glyph_name, true),
        app.font.kern_group(&app.session.glyph_name, false),
    );
    let mark = app
        .font
        .glyphs
        .iter()
        .find(|glyph| glyph.name == app.session.glyph_name)
        .and_then(|glyph| glyph.mark.as_deref())
        .and_then(|label| app.palette.mark(label));
    editor(
        app.session.clone(),
        app.palette.clone(),
        groups,
        app.inspector.coord_quadrant,
        mark,
        app.tool,
        app.sketch.clone(),
        app.font.active(),
        app.tool_before_space_pan.is_some(),
        view,
        ghosts,
        interp,
        app.underlay(),
        app.has_text_session.then(|| {
            // Headless evidence can start with one logical range
            // selected; live selection remains widget-owned.
            let selection = crate::application::env::LaunchOptions::current().text_selection;
            text_tool::TextInputs::for_editor(app)
                .with_context(app.text_context_id())
                .with_text(&app.initial_text)
                .with_direction(app.text_dir)
                .with_selection(selection)
                .with_shaping_options(
                    &app.text_feature_overrides,
                    app.text_script.as_deref(),
                    app.text_language.as_deref(),
                )
        }),
        app.shapes_current_ghost(),
        app.editor_focus.clone(),
        |app: &mut Workspace, ev| match ev {
            modes::glyph_editor::EditorEvent::Interpolation(event) => {
                app.interpolation_event(event);
            }
            modes::glyph_editor::EditorEvent::CoordReference(reference) => {
                app.set_coord_reference(reference);
            }
            modes::glyph_editor::EditorEvent::Selection => {
                app.refresh_coord_bufs();
            }
            modes::glyph_editor::EditorEvent::Edited => {
                app.finish_open_glyph_refresh();
                app.refresh_coord_bufs();
            }
            modes::glyph_editor::EditorEvent::ToggleComponentAlignment => {
                app.command_toggle_component_alignment();
            }
            modes::glyph_editor::EditorEvent::AiShapeBox { rect } => app.shapes_box_set(rect),
            modes::glyph_editor::EditorEvent::AiShapeDraw { rect, seed } => {
                app.shapes_redraw(rect, seed);
            }
            modes::glyph_editor::EditorEvent::AiShapeDrop => app.shapes_drop(),
            modes::glyph_editor::EditorEvent::AiShapeKept { ghost } => {
                app.shapes_accept(&ghost);
            }
            modes::glyph_editor::EditorEvent::Undo => {
                app.undo_open_glyph(false);
                if app.off_master_editable() {
                    app.sync_off_master_session();
                }
            }
            modes::glyph_editor::EditorEvent::Redo => {
                app.undo_open_glyph(true);
                if app.off_master_editable() {
                    app.sync_off_master_session();
                }
            }
            modes::glyph_editor::EditorEvent::KernGroup(first, group) => {
                app.set_kern_group(first, group);
            }
            modes::glyph_editor::EditorEvent::MetricsKey(slot, key) => {
                app.set_metrics_key_from_buf(slot, &key);
            }
            modes::glyph_editor::EditorEvent::NudgeSidebearing { left, delta } => {
                app.nudge_sidebearing(left, delta);
            }
            modes::glyph_editor::EditorEvent::RemoveKernPair(a, b) => app.delete_kern_pair(&a, &b),
            modes::glyph_editor::EditorEvent::PreviewKern(gap) => app.preview.proof_drag_gap = gap,
            modes::glyph_editor::EditorEvent::KernPair(first, second, value) => {
                app.preview.proof_drag_gap = None;
                app.inspector.kern_first_buf = first;
                app.inspector.kern_second_buf = second;
                app.inspector.kern_value_buf = value.to_string();
                app.set_kern_pair_from_bufs();
            }
            modes::glyph_editor::EditorEvent::TextChanged(text) => app.set_editor_text(text),
            modes::glyph_editor::EditorEvent::SketchChanged => {
                app.note = "Sketch ink changed; the glyph outline is unchanged".into();
            }
            modes::glyph_editor::EditorEvent::TextProofSelection(selection) => {
                app.text_proof_selection =
                    Some(crate::application::state::workspace::TextProofCapture {
                        context: app.text_context_id(),
                        source: app.font.project.source_id(app.font.active()),
                        document_revision: app.font.project.document_revision(),
                        axis_values: app.axis_values.clone(),
                        selection,
                    });
            }
            modes::glyph_editor::EditorEvent::EnterComponent(id) => app.enter_component(id),
            modes::glyph_editor::EditorEvent::EnterPart { owner, point } => {
                app.enter_part(owner, point.as_slice());
            }
            modes::glyph_editor::EditorEvent::ExitComponent => {
                app.exit_component();
            }
            modes::glyph_editor::EditorEvent::OpenGlyphTab(name) => app.open_glyph_tab(&name),
            modes::glyph_editor::EditorEvent::SetVerticalOrigin(value) => {
                app.set_v_origin_from_buf(format!("{}", value.round()));
            }
            modes::glyph_editor::EditorEvent::SetVerticalAdvance(value) => {
                app.set_v_advance_from_buf(format!("{}", value.round()));
            }
            modes::glyph_editor::EditorEvent::EditGlyph { name, tool } => {
                if let Some(index) = app.font.index_of(&name) {
                    app.edit_text_sort_glyph(index, tool);
                }
            }
        },
    )
    .read_only_instance(
        !app.can_edit_at_current_location()
            && !app.off_master_editable()
            && !app.interpolation_is_active(),
    )
    .preview_hold(app.font.project.preview_hold())
    .interpolation(if app.interpolation_is_active() {
        app.interpolation_canvas().ok()
    } else {
        None
    })
}
