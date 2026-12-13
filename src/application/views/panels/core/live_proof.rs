// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The Proof section of the editor panel: the open glyph in a proof sample of its script,
//! shaped from the live outline, so that it follows each edit before the font is saved.
//! The samples are those of the proof view: the defaults and the project's sample file.

use std::sync::Arc;

use crate::application::design::recipes::{self, Group, Row, rows::SliderOptions};
use crate::application::state::workspace::Workspace;
use crate::application::views::modes::specimen;
use xilem::WidgetView;

/// The collapse key and the title of the section.
pub(crate) const KEY: &str =
    crate::application::controller::features::review_reading::PROOF_SECTION_KEY;

pub(crate) fn section(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let samples = app.glyph_proof_samples();
    let shown = app.glyph_proof_sample(app.preview.panel_sample.as_deref());
    let mut rows = Vec::new();
    let mut controls = Vec::new();
    // A folded section shows nothing, so it does not shape the sample or read the font for it.
    let open = !app.collapsed.contains(KEY);
    if let Some(sample) = shown.as_ref().filter(|_| open) {
        let text = app.proof_sample_text(sample);
        let vertical_sample = text
            .chars()
            .filter_map(runebender::text::proof_samples::SampleScript::of)
            .any(runebender::text::proof_samples::SampleScript::has_vertical_proof);
        if vertical_sample {
            controls.push(Row::Choice {
                options: vec!["Horizontal".into(), "Vertical".into()],
                chosen: usize::from(app.preview.panel_vertical),
                on_pick: Arc::new(|app, index| app.preview.panel_vertical = index == 1),
            });
        }
        match specimen::live_block(
            app,
            &text,
            app.preview.panel_proof_size,
            vertical_sample && app.preview.panel_vertical,
        ) {
            Some((block, ascender, descender)) => {
                rows.push(specimen::proof_row(app, block, ascender, descender));
            }
            None => rows.push(Row::meta("The sample has no drawn glyphs.".into())),
        }
        let missing = missing_characters(app, &text);
        if !missing.is_empty() {
            rows.push(Row::meta(format!("Not in the font: {missing}")));
        }
    }
    // The controls come first, so they stay in place while the sample's height changes.
    if samples.len() > 1 {
        let keys: Vec<String> = samples.iter().map(|sample| sample.key.clone()).collect();
        controls.push(Row::Dropdown {
            key: "Proof sample list",
            caption: "Sample".into(),
            choices: samples.iter().map(|sample| sample.label.clone()).collect(),
            chosen: shown
                .as_ref()
                .and_then(|shown| keys.iter().position(|key| *key == shown.key)),
            on_pick: Arc::new(move |app: &mut Workspace, index| {
                if let Some(key) = keys.get(index) {
                    app.preview.panel_sample = Some(key.clone());
                }
            }),
        });
    }
    let (min, max) = specimen::LIVE_EM_RANGE;
    controls.push(Row::Slider {
        options: SliderOptions::default(),
        caption: "Size".into(),
        min,
        max,
        value: app.preview.panel_proof_size,
        on_change: Arc::new(|app: &mut Workspace, size| app.preview.panel_proof_size = size),
    });
    controls.extend(rows);
    let mut groups = vec![Group::new("", controls)];
    if let Some(error) = &app.preview.proof_samples.error {
        groups.push(Group::new("", vec![Row::body_text(error.clone())]));
    }
    recipes::section_of(app, KEY, KEY, groups).mount()
}

/// The characters of `text` that no glyph of the font has, at most eight, as `U+05B8` codes.
fn missing_characters(app: &Workspace, text: &str) -> String {
    let inputs = crate::application::controller::features::text::TextInputs::new(&app.font);
    let mut missing: Vec<char> = text
        .chars()
        .filter(|c| !c.is_whitespace() && !inputs.covers(*c))
        .collect();
    missing.sort_unstable();
    missing.dedup();
    missing
        .iter()
        .take(8)
        .map(|c| format!("U+{:04X}", u32::from(*c)))
        .collect::<Vec<_>>()
        .join(", ")
}
