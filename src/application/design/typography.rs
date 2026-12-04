// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Bundled typefaces and common text controls for the editor interface.

use super::UI_FONT_FAMILY;
use masonry::core::ArcStr;
use xilem::core::{MessageCtx, MessageResult, Mut, View, ViewMarker};
use xilem::{Pod, ViewCtx};

/// The interface font that ships with the editor.
pub(crate) const UI_FONT: &[u8] = include_bytes!("../../../assets/fonts/VirtuaGrotesk-Regular.ttf");

/// The companion medium face used for section titles.
pub(crate) const UI_FONT_MEDIUM: &[u8] =
    include_bytes!("../../../assets/fonts/VirtuaGrotesk-Medium.ttf");

/// Keep changing digits on a fixed advance in all interface readouts.
pub(crate) fn tabular_numerals() -> masonry::core::StyleProperty {
    masonry::core::StyleProperty::FontFeatures("'tnum'".into())
}

/// A stock label with tabular numerals in the interface font.
pub(crate) fn label(text: impl Into<ArcStr>) -> UiLabel {
    UiLabel(
        xilem::view::label(text)
            .font(UI_FONT_FAMILY)
            .text_size(runebender::ui::theme::Typography::default().body_size),
    )
}

/// Xilem exposes font family and weight but does not yet forward OpenType features.
pub(crate) struct UiLabel(xilem::view::Label);

impl UiLabel {
    pub(crate) fn text_size(self, size: f32) -> Self {
        Self(self.0.text_size(size))
    }

    pub(crate) fn text_alignment(self, alignment: masonry::TextAlign) -> Self {
        Self(self.0.text_alignment(alignment))
    }

    pub(crate) fn weight(self, weight: masonry::parley::style::FontWeight) -> Self {
        Self(self.0.weight(weight))
    }
}

impl ViewMarker for UiLabel {}

impl<State: 'static, Action> View<State, Action, ViewCtx> for UiLabel {
    type Element = Pod<masonry::widgets::Label>;
    type ViewState = ();

    fn build(&self, ctx: &mut ViewCtx, state: &mut State) -> (Self::Element, ()) {
        let (mut pod, ()) =
            <xilem::view::Label as View<State, Action, ViewCtx>>::build(&self.0, ctx, state);
        pod.new_widget.widget = Box::new(pod.new_widget.widget.with_style(tabular_numerals()));
        (pod, ())
    }

    fn rebuild(
        &self,
        prev: &Self,
        view_state: &mut (),
        ctx: &mut ViewCtx,
        element: Mut<'_, Self::Element>,
        state: &mut State,
    ) {
        <xilem::view::Label as View<State, Action, ViewCtx>>::rebuild(
            &self.0, &prev.0, view_state, ctx, element, state,
        );
    }

    fn teardown(&self, _: &mut (), _: &mut ViewCtx, _: Mut<'_, Self::Element>) {}

    fn message(
        &self,
        _: &mut (),
        _: &mut MessageCtx,
        _: Mut<'_, Self::Element>,
        _: &mut State,
    ) -> MessageResult<Action> {
        MessageResult::Stale
    }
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
        .text_size(runebender::ui::theme::Typography::default().body_size)
}
