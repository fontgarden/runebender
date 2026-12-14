// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The pressable widgets every control is built from. Each takes its look
//! from a [`ControlStyle`](super::ControlStyle).

pub(crate) mod control;
pub(crate) mod icon_button;

/// Shared marker for the Masters map and the Coordinates reference grid.
pub(crate) fn map_point(
    painter: &mut masonry::imaging::Painter<'_>,
    center: kurbo::Point,
    background: xilem::Color,
    ring: xilem::Color,
    current: bool,
    on_slice: bool,
) {
    use masonry::kurbo::{Circle, Stroke};
    let radius = if current {
        6.5
    } else if on_slice {
        4.5
    } else {
        3.5
    };
    let circle = Circle::new(center, radius);
    painter.fill(circle, background).draw();
    painter
        .stroke(circle, &Stroke::new(super::SLIDER_TRACK_THICKNESS), ring)
        .draw();
    if current {
        painter.fill(Circle::new(center, 2.8), ring).draw();
    }
}
