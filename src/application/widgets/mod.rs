// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Reusable Masonry widgets, grouped into generic `primitives` and `font` widgets.

pub(crate) mod font;
pub(crate) mod primitives;

pub(crate) use self::font::{
    letter_chips, model_strip, preview_blur, proof_pencil, proof_text, swatch_strip,
};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use self::primitives::frame_stats;
pub(crate) use self::primitives::{
    cap_height, code_editor, context_menu, drag_region, even_row, gesture_slider, ground,
    icon_paint, input_typography, keyed_canvas, menu_shell, panel_frame, popover_overlay,
    quiet_split, rounded_clip,
    row_window, scroll_viewport, selectable_text, shortcuts, source_text_area, tail_list,
    text_label, tool_group, working_wash,
};
