// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The nine-point reference picker and four live fields for a rectangular selection.

use masonry::imaging::Painter;
use masonry::kurbo::{Line, Point, Rect, Stroke};
#[cfg(test)]
use masonry::layout::{Dim, Length};
#[cfg(test)]
use masonry::properties::Dimensions;
use runebender::outline::path::Quadrant;
#[cfg(test)]
use xilem::WidgetView;
#[cfg(test)]
use xilem::style::Style;
#[cfg(test)]
use xilem::view::{FlexExt as _, sized_box, zstack};

#[cfg(test)]
use super::{Workspace, column, input_typography, panel_value, row, text_input};
#[cfg(test)]
use crate::application::design::controls::icon_button::icon_button;
use crate::application::design::theme::Palette;
#[cfg(test)]
use crate::application::design::{
    COORD_LABEL_WIDTH, ControlSize, DOCK_WIDTH, INPUT_HORIZONTAL_INSET, Region,
};
use crate::application::design::{ControlKind, ControlStyle, Space};
#[cfg(test)]
use crate::application::widgets::text_label;
#[cfg(test)]
use xilem::core::one_of::Either;

/// A displayed coordinate and the existing live editor operation that changes it.
#[cfg(test)]
pub(crate) struct BoundsField {
    value: String,
    enabled: bool,
    on_change: fn(&mut Workspace, String),
}

#[cfg(test)]
impl BoundsField {
    pub(crate) fn new(value: &str, enabled: bool, on_change: fn(&mut Workspace, String)) -> Self {
        Self {
            value: value.to_owned(),
            enabled,
            on_change,
        }
    }
}

/// Geometry in font coordinates, edited about one of the nine points of its bounds.
#[cfg(test)]
pub(crate) struct BoundsEditor {
    pub(crate) reference: Quadrant,
    pub(crate) on_reference: fn(&mut Workspace, Quadrant),
    pub(crate) x: BoundsField,
    pub(crate) y: BoundsField,
    pub(crate) width: BoundsField,
    pub(crate) height: BoundsField,
}

#[cfg(test)]
impl BoundsEditor {
    pub(super) fn view(self, pal: &Palette) -> impl WidgetView<Workspace> + use<> {
        let content_width = DOCK_WIDTH - 2.0 * pal.layout.panel_inset;
        let picker_edge =
            (pal.layout.control_height * 2.0 + pal.layout.caption_gap).min(content_width / 3.0);
        let picker = reference_picker(pal, self.reference, self.on_reference, picker_edge);
        let size = pal.typography.body_size;
        let label_width = text_label::width("W", size).max(COORD_LABEL_WIDTH);
        let field_width = label_width
            + Space::Sm.px()
            + 2.0 * (INPUT_HORIZONTAL_INSET + pal.stroke)
            + text_label::width("0000", size);
        let x = field(pal, "X", "X position", self.x, label_width);
        let y = field(pal, "Y", "Y position", self.y, label_width);
        let w = field(pal, "W", "Width", self.width, label_width);
        let h = field(pal, "H", "Height", self.height, label_width);
        if content_width < picker_edge + 2.0 * (Space::Md.px() + field_width) {
            return Either::A(
                column(Region::List, (picker, x, w, y, h)).gap(Length::px(pal.layout.caption_gap)),
            );
        }
        let pair = |a, b| row(Region::Inline, (a, b)).gap(Space::Md);
        let fields = column(
            Region::List,
            (
                pair(x.flex(1.0), w.flex(1.0)),
                pair(y.flex(1.0), h.flex(1.0)),
            ),
        )
        .gap(Length::px(pal.layout.caption_gap));
        Either::B(row(Region::Inline, (picker, fields.flex(1.0))).gap(Space::Md))
    }
}

const REFERENCES: [[(Quadrant, &str); 3]; 3] = [
    [
        (Quadrant::TopLeft, "Top left reference"),
        (Quadrant::Top, "Top reference"),
        (Quadrant::TopRight, "Top right reference"),
    ],
    [
        (Quadrant::Left, "Left reference"),
        (Quadrant::Center, "Center reference"),
        (Quadrant::Right, "Right reference"),
    ],
    [
        (Quadrant::BottomLeft, "Bottom left reference"),
        (Quadrant::Bottom, "Bottom reference"),
        (Quadrant::BottomRight, "Bottom right reference"),
    ],
];

fn reference_centers(edge: f64) -> [f64; 3] {
    // Inset the lattice without shrinking the nine equal pointer targets.
    let inset = edge / 6.0 + Space::Xs.px();
    [inset, edge / 2.0, edge - inset]
}

fn paint_lattice(painter: &mut Painter<'_>, rect: Rect, track: xilem::Color) {
    let centers = reference_centers(rect.width());
    let stroke = Stroke::new(crate::application::design::SLIDER_TRACK_THICKNESS);
    let at = |x, y| Point::new(rect.x0 + x, rect.y0 + y);
    for pos in centers {
        painter
            .stroke(
                Line::new(at(pos, centers[0]), at(pos, centers[2])),
                &stroke,
                track,
            )
            .draw();
        painter
            .stroke(
                Line::new(at(centers[0], pos), at(centers[2], pos)),
                &stroke,
                track,
            )
            .draw();
    }
}

/// The canvas uses the inspector's reference targets inside its painted field.
pub(crate) fn paint_reference_picker(
    painter: &mut Painter<'_>,
    pal: &Palette,
    rect: Rect,
    reference: Quadrant,
) {
    paint_lattice(painter, rect, pal.slider_track());
    let centers = reference_centers(rect.width());
    for (y, row) in REFERENCES.iter().enumerate() {
        for (x, &(quadrant, _)) in row.iter().enumerate() {
            let selected = quadrant == reference;
            let face = ControlStyle::new(pal, ControlKind::ReferencePoint)
                .selected(pal, selected)
                .face(false, false);
            crate::application::design::controls::map_point(
                painter,
                Point::new(rect.x0 + centers[x], rect.y0 + centers[y]),
                face.fill,
                face.ink,
                selected,
                true,
            );
        }
    }
}

#[cfg(test)]
fn reference_picker(
    pal: &Palette,
    reference: Quadrant,
    on_reference: fn(&mut Workspace, Quadrant),
    edge: f64,
) -> impl WidgetView<Workspace> + use<> {
    let target = edge / 3.0;
    let centers = reference_centers(edge);
    let mark = ControlSize::Dot.px().min(target);
    let rows = std::array::from_fn::<_, 3, _>(|y| {
        let targets = std::array::from_fn::<_, 3, _>(|x| {
            let (quadrant, name) = REFERENCES[y][x];
            let selected = quadrant == reference;
            let style = ControlStyle::new(pal, ControlKind::ReferencePoint).selected(pal, selected);
            let icon = if selected {
                "coordinate-dot-selected"
            } else {
                "coordinate-dot"
            };
            icon_button(style, icon, name, move |app| on_reference(app, quadrant))
                .tile_size(target)
                .mark_frame(Rect::from_center_size(
                    (
                        centers[x] - x as f64 * target,
                        centers[y] - y as f64 * target,
                    ),
                    (mark, mark),
                ))
        });
        row(Region::List, targets).gap(Space::None)
    });
    let targets = column(Region::List, rows).gap(Space::None);
    let track = pal.slider_track();
    let grid = sized_box(
        crate::application::widgets::keyed_canvas::keyed_canvas(track, move |_, scene, size| {
            paint_lattice(&mut Painter::new(scene), size.to_rect(), track);
        })
        .alt_text(""),
    )
    .dims(Dimensions::fixed(Length::px(edge), Length::px(edge)));
    sized_box(zstack((grid, targets)))
        .background_color(pal.field())
        .border_color(pal.field_outline)
        .border_width(Length::px(pal.field_stroke))
        .corner_radius(Length::px(pal.control_radius))
        .dims(Dimensions::fixed(Length::px(edge), Length::px(edge)))
}

#[cfg(test)]
fn field(
    pal: &Palette,
    letter: &'static str,
    name: &'static str,
    field: BoundsField,
    label_width: f64,
) -> impl WidgetView<Workspace> + use<> {
    let caption = sized_box(panel_value(pal, letter)).dims(Dimensions::new(
        Dim::Fixed(Length::px(label_width)),
        Dim::Auto,
    ));
    let input = text_input(field.value, field.on_change)
        .text_color(pal.text)
        .disabled(!field.enabled);
    let control = sized_box(input_typography::input_typography(input, pal).field_name(name)).dims(
        Dimensions::new(
            Dim::Stretch,
            Dim::Fixed(Length::px(pal.layout.control_height)),
        ),
    );
    row(Region::Inline, (caption, control.flex(1.0))).gap(Space::Sm)
}
