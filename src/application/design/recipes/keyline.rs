// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Single-edge rules that do not consume layout space.

use crate::application::widgets::keyed_canvas::keyed_canvas;
use masonry::layout::{Dim, Length, UnitPoint};
use masonry::properties::Dimensions;
use xilem::style::Style;
use xilem::view::{ZStackExt as _, sized_box};
use xilem::{Color, WidgetView};

#[derive(Clone, Copy)]
enum KeylineEdge {
    Top,
    Bottom,
}

/// Overlay a palette keyline at one edge without consuming layout space.
fn edge_keyline<State, V>(
    content: V,
    edge: KeylineEdge,
    color: Color,
    stroke: f64,
) -> impl WidgetView<State, Widget: Sized> + use<State, V>
where
    State: 'static,
    V: WidgetView<State>,
{
    let (dimensions, alignment) = match edge {
        KeylineEdge::Top => (
            Dimensions::new(Dim::Stretch, Dim::Fixed(Length::px(stroke))),
            UnitPoint::TOP,
        ),
        KeylineEdge::Bottom => (
            Dimensions::new(Dim::Stretch, Dim::Fixed(Length::px(stroke))),
            UnitPoint::BOTTOM,
        ),
    };
    xilem::view::zstack((
        content.alignment(UnitPoint::TOP_LEFT),
        sized_box(keyed_canvas(color, move |_, scene, size| {
            use masonry::imaging::Painter;
            let mut painter = Painter::new(scene);
            painter.fill(size.to_rect(), color).draw();
        }))
        .dims(dimensions)
        .alignment(alignment),
    ))
}

/// Overlay a hairline on the top edge without changing the layout.
pub(crate) fn top_keyline<State, V>(
    content: V,
    color: Color,
    stroke: f64,
) -> impl WidgetView<State, Widget: Sized> + use<State, V>
where
    State: 'static,
    V: WidgetView<State>,
{
    edge_keyline(content, KeylineEdge::Top, color, stroke)
}

/// Overlay a hairline on the bottom edge without changing the layout.
pub(crate) fn bottom_keyline<State, V>(
    content: V,
    color: Color,
    stroke: f64,
) -> impl WidgetView<State, Widget: Sized> + use<State, V>
where
    State: 'static,
    V: WidgetView<State>,
{
    edge_keyline(content, KeylineEdge::Bottom, color, stroke)
}
