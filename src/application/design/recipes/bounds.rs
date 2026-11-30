// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The nine-point reference picker and four live fields for a rectangular selection.

use masonry::kurbo::Rect;
use masonry::layout::{Dim, Length};
use masonry::properties::Dimensions;
use runebender::outline::path::Quadrant;
use xilem::WidgetView;
use xilem::style::Style;
use xilem::view::{FlexExt as _, sized_box, zstack};

use super::{Workspace, column, icon_paint, input_typography, label, row, text_input};
use crate::application::design::controls::icon_button::icon_button;
use crate::application::design::theme::Palette;
use crate::application::design::{
    COORD_LABEL_WIDTH, COORD_PICKER_EDGE, COORD_PICKER_INSET, COORD_PICKER_TARGET, ControlKind,
    ControlSize, ControlStyle, Region, Space, TextSize,
};

/// A displayed coordinate and the existing live editor operation that changes it.
pub(crate) struct BoundsField {
    value: String,
    enabled: bool,
    on_change: fn(&mut Workspace, String),
}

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
pub(crate) struct BoundsEditor {
    pub(crate) reference: Quadrant,
    pub(crate) on_reference: fn(&mut Workspace, Quadrant),
    pub(crate) x: BoundsField,
    pub(crate) y: BoundsField,
    pub(crate) width: BoundsField,
    pub(crate) height: BoundsField,
}

impl BoundsEditor {
    pub(super) fn view(self, pal: &Palette) -> impl WidgetView<Workspace> + use<> {
        let picker = reference_picker(pal, self.reference, self.on_reference);
        let pair = |a, b| row(Region::Inline, (a, b)).gap(Space::Md);
        let fields = column(
            Region::List,
            (
                pair(
                    field(pal, "X", "X position", self.x).flex(1.0),
                    field(pal, "W", "Width", self.width).flex(1.0),
                ),
                pair(
                    field(pal, "Y", "Y position", self.y).flex(1.0),
                    field(pal, "H", "Height", self.height).flex(1.0),
                ),
            ),
        )
        .gap(Space::Sm);
        row(Region::Inline, (picker, fields.flex(1.0))).gap(Space::Md)
    }
}

fn reference_picker(
    pal: &Palette,
    reference: Quadrant,
    on_reference: fn(&mut Workspace, Quadrant),
) -> impl WidgetView<Workspace> + use<> {
    let choices = [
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
    let mark = ControlSize::Dot.px();
    let near = COORD_PICKER_INSET + mark / 2.0;
    let centers = [near, COORD_PICKER_TARGET / 2.0, COORD_PICKER_TARGET - near];
    let rows = std::array::from_fn::<_, 3, _>(|y| {
        let targets = std::array::from_fn::<_, 3, _>(|x| {
            let (quadrant, name) = choices[y][x];
            let selected = quadrant == reference;
            let style = ControlStyle::new(pal, ControlKind::ReferencePoint).selected(pal, selected);
            let icon = if selected {
                "coordinate-dot-selected"
            } else {
                "coordinate-dot"
            };
            icon_button(style, icon, name, move |app| on_reference(app, quadrant))
                .tile_size(COORD_PICKER_TARGET)
                .mark_frame(Rect::from_center_size(
                    (centers[x], centers[y]),
                    (mark, mark),
                ))
        });
        row(Region::List, targets).gap(Space::None)
    });
    let targets = column(Region::List, rows).gap(Space::None);
    let grid = icon_paint::view("coordinate-grid", "", pal.outline, COORD_PICKER_EDGE);
    sized_box(zstack((grid, targets))).dims(Dimensions::fixed(
        Length::px(COORD_PICKER_EDGE),
        Length::px(COORD_PICKER_EDGE),
    ))
}

fn field(
    pal: &Palette,
    letter: &'static str,
    name: &'static str,
    field: BoundsField,
) -> impl WidgetView<Workspace> + use<> {
    let caption = sized_box(
        label(letter)
            .text_size(TextSize::Body.px())
            .text_alignment(masonry::TextAlign::End)
            .color(pal.text_muted),
    )
    .dims(Dimensions::new(
        Dim::Fixed(Length::px(COORD_LABEL_WIDTH)),
        Dim::Auto,
    ));
    let input = text_input(field.value, field.on_change)
        .text_color(pal.text)
        .disabled(!field.enabled);
    let control =
        sized_box(input_typography::input_typography(input, pal.text).field_name(name)).dims(
            Dimensions::new(Dim::Stretch, Dim::from(ControlSize::Control)),
        );
    row(Region::Inline, (caption, control.flex(1.0))).gap(Space::Sm)
}
