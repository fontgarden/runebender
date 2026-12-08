// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The List view: one row per glyph, one column per property, behind
//! the bottom bar's List box: a mark cell, the name, Unicode, width,
//! LSB, RSB, the two kerning groups, and the category.

use crate::application::widgets::row_window::rows;
use crate::application::design::controls::control::control;
use crate::application::design::{
    ControlKind, ControlStyle, Region, Space, column as xcolumn, row as xrow,
};
use crate::application::views::label;
use crate::application::state::workspace::Workspace;
use masonry::layout::{Dim, Length};
use masonry::properties::Dimensions;
use xilem::WidgetView;
use xilem::style::Style;
use xilem::view::FlexExt as _;
use xilem::view::sized_box;

/// Column widths for the compact list layout.
const W_UNI: f64 = 68.0;
const W_NUM: f64 = 52.0;
const W_GROUP: f64 = 84.0;
const W_CAT: f64 = 92.0;

pub(crate) fn glyph_list(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let pal = &app.palette;
    fn col<V: WidgetView<Workspace> + 'static>(
        w: f64,
        v: V,
    ) -> impl WidgetView<Workspace> + use<V> {
        sized_box(v).dims(Dimensions::new(Dim::Fixed(Length::px(w)), Dim::Auto))
    }
    let head = |text: &'static str, w: f64| {
        col(
            w,
            label(text)
                .text_size(pal.typography.body_size)
                .color(pal.text_muted),
        )
    };
    let header = xrow(
        Region::Inline,
        (
            col(14.0, label("")),
            label("Name")
                .text_size(pal.typography.body_size)
                .color(pal.text_muted)
                .flex(1.0),
            head("Unicode", W_UNI),
            head("Width", W_NUM),
            head("LSB", W_NUM),
            head("RSB", W_NUM),
            head("Group L", W_GROUP),
            head("Group R", W_GROUP),
            head("Category", W_CAT),
        ),
    );
    let cells = app.filtered_cells();
    let count = cells.len();
    let rows = rows(count, 24.0, Space::Xs.px(), move |app: &Workspace, row| {
        let pal = &app.palette;
        let cell = &cells[row];
        let index = cell.index;
        let entry = &app.font.glyphs[index];
        let selected = app.selected == Some(index) || app.multi_selected.contains(&index);
        let style = ControlStyle::new(pal, ControlKind::Row).selected(pal, selected);
        let fg = style.ink();
        let muted = style.secondary_ink(pal);
        let (lsb, rsb) = if entry.ink.is_zero_area() {
            (String::new(), String::new())
        } else {
            (
                format!("{:.0}", entry.ink.x0),
                format!("{:.0}", entry.advance - entry.ink.x1),
            )
        };
        let strip = |g: String| g.replace("public.kern1.", "").replace("public.kern2.", "");
        let value = |text: String, w: f64| {
            col(
                w,
                label(text).text_size(pal.typography.body_size).color(muted),
            )
        };
        let mark = crate::application::design::recipes::mark_dot(pal, cell.mark);
        let unicode = entry
            .codepoint
            .map(|c| format!("U+{:04X}", c as u32))
            .unwrap_or_default();
        let width = format!("{:.0}", entry.advance);
        let left = strip(app.font.kern_group(&entry.name, true));
        let right = strip(app.font.kern_group(&entry.name, false));
        let category = entry.category.display_name();
        let mut description = format!("Glyph {} of {count}. Width {width}. {category}.", row + 1);
        for (label, value) in [
            ("Unicode", &unicode),
            ("LSB", &lsb),
            ("RSB", &rsb),
            ("Group L", &left),
            ("Group R", &right),
        ] {
            if !value.is_empty() {
                use std::fmt::Write as _;
                write!(description, " {label} {value}.").expect("writing into a String");
            }
        }
        control(
            style,
            xrow(
                Region::Inline,
                (
                    col(14.0, mark),
                    label(entry.name.clone())
                        .text_size(pal.typography.body_size)
                        .color(fg)
                        .flex(1.0),
                    value(unicode, W_UNI),
                    value(width, W_NUM),
                    value(lsb, W_NUM),
                    value(rsb, W_NUM),
                    value(left, W_GROUP),
                    value(right, W_GROUP),
                    value(category.to_string(), W_CAT),
                ),
            ),
            move |app: &mut Workspace| {
                app.note.clear();
                app.grid_select(index, false, false);
            },
        )
        .accessibility_summary(entry.name.clone(), description)
        .padding(Space::None)
    });
    xcolumn(Region::List, (header, rows.flex(1.0)))
}
