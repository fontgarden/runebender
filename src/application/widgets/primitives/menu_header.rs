// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Editor controls beside the in-window application menus.
//!
//! Save state follows the menus; tools and tabs stay at the trailing edge.
//! The document name remains in the footer.

use crate::application::design::typography::label;
use crate::application::state::workspace::AppState;
use crate::application::views::chrome::document_header;
use xilem::WidgetView;
use xilem::core::lens;
use xilem::view::sized_box;

pub(super) fn view(app: &AppState) -> Box<xilem::AnyWidgetView<AppState>> {
    if app.workspace.is_some() {
        lens(document_header, |app: &mut AppState| {
            app.workspace
                .as_mut()
                .expect("document header has a workspace")
        })
        .boxed()
    } else {
        sized_box(label("")).boxed()
    }
}
