// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What the window shows: the canvases, the panels, the chrome, the
//! render tree, the design system, the recipes, and the theme.

use crate::application::design::TextSize;
pub(crate) use crate::application::design::UI_FONT_FAMILY;

#[cfg(not(target_arch = "wasm32"))]
mod background;
pub(crate) mod canvas;
pub(crate) mod chrome;
mod launch_scene;
pub(crate) mod panels;
pub(crate) mod render;

/// The interface font that ships with the editor.
pub(crate) const UI_FONT: &[u8] = include_bytes!("../../../assets/fonts/VirtuaGrotesk-Regular.ttf");

/// Stock widget properties in the initial theme, for hosts and tests
/// that start before a window can follow the active theme.
pub(crate) fn default_property_set() -> masonry::core::DefaultProperties {
    let theme_id = crate::application::platform::themes::catalog().initial_id();
    crate::application::design::stock::widget_properties(
        &crate::application::design::theme::Palette::load(theme_id),
    )
}

/// A label in the interface font.
pub(crate) fn label(text: impl Into<masonry::core::ArcStr>) -> xilem::view::Label {
    xilem::view::label(text)
        .font(UI_FONT_FAMILY)
        .text_size(TextSize::Body.px())
}

/// Editable text in the interface font.
pub(crate) fn text_input<F, State, Action: 'static>(
    contents: String,
    on_changed: F,
) -> xilem::view::TextInput<State, Action>
where
    F: Fn(&mut State, String) -> Action + Send + Sync + 'static,
    State: 'static,
{
    xilem::view::text_input(contents, on_changed)
        .font(UI_FONT_FAMILY)
        .text_size(TextSize::Body.px())
}
