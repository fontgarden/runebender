// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Generic UI widget primitives owned by the application.

pub(crate) mod cap_height;
pub(crate) mod code_editor;
#[cfg(not(target_os = "macos"))]
pub(crate) mod command_picker;
pub(crate) mod context_menu;
pub(crate) mod drag_region;
pub(crate) mod even_row;
pub(crate) mod frame_stats;
pub(crate) mod gesture_slider;
pub(crate) mod ground;
pub(crate) mod icon_paint;
pub(crate) mod input_typography;
pub(crate) mod keyed_canvas;
pub(crate) mod menu_shell;
pub(crate) mod panel_frame;
pub(crate) mod popover_overlay;
pub(crate) mod quiet_split;
mod quiet_split_widget;
pub(crate) mod rounded_clip;
pub(crate) mod row_window;
pub(crate) mod scroll_viewport;
pub(crate) mod selectable_text;
pub(crate) mod shortcuts;
pub(crate) mod source_text_area;
pub(crate) mod tail_list;
pub(crate) mod text_label;
pub(crate) mod tool_group;
pub(crate) mod working_wash;
