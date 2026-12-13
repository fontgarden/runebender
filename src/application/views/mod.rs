// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What the window shows: the center modes, the panels, the chrome, the
//! render tree, the design system, the recipes, and the theme.

pub(crate) use crate::application::design::typography::{UI_FONT, UI_FONT_MEDIUM, label};

#[cfg(test)]
pub(crate) use crate::application::design::typography::text_input;

#[cfg(not(target_arch = "wasm32"))]
mod background;
pub(crate) mod chrome;
mod launch_scene;
pub(crate) mod modes;
pub(crate) mod panels;
pub(crate) mod render;

/// Stock widget properties in the initial theme, for hosts and tests
/// that start before a window can follow the active theme.
pub(crate) fn default_property_set() -> masonry::core::DefaultProperties {
    let theme_id = crate::application::services::themes::catalog().initial_id();
    crate::application::design::stock::widget_properties(
        &crate::application::design::theme::Palette::load(theme_id),
    )
}
