// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Glyph comparison rows with a common em scale, including project-local reference faces.

use super::{comparison_bounds, comparison_transforms};
use crate::application::controller::features::review::{
    ReviewComparison, ReviewDrawing, ReviewMode,
};
use crate::application::design::areas::proof as design;
use crate::application::design::recipes::{self, proof as page};
use crate::application::design::theme::Palette;
use crate::application::design::{Region, Space, column, row};
use crate::application::state::workspace::Workspace;
use crate::application::widgets::scroll_viewport::portal;
use masonry::imaging::Painter;
use masonry::kurbo::Size;
use masonry::layout::{Dim, Length};
use masonry::properties::Dimensions;
use std::sync::Arc;
use xilem::style::Style;
use xilem::view::{FlexExt as _, canvas, sized_box};
use xilem::{AnyWidgetView, WidgetView};

pub(crate) struct Card {
    pub(crate) label: String,
    pub(crate) drawing: Option<ReviewDrawing>,
    pub(crate) error: Option<String>,
}

/// The reference faces to show for a character: the ones that cover it. A
/// Hebrew glyph then gets the Hebrew references and not empty cards for the
/// Arabic ones. If no face covers the character, every face is returned, so
/// that the cards say why they are empty.
pub(crate) fn faces(
    app: &Workspace,
    character: Option<char>,
) -> Vec<&runebender::font::reference::ReferenceFace> {
    let selected = app
        .review
        .reading
        .references
        .selected(app.review_reference_weight());
    let covering: Vec<_> = selected
        .iter()
        .copied()
        .filter(|face| character.is_some_and(|character| face.covers(character)))
        .collect();
    if covering.is_empty() {
        selected
    } else {
        covering
    }
}

/// The exact reference drawings shared by the native page and agent proof capture.
pub(crate) fn cards(app: &Workspace, character: Option<char>) -> Vec<Card> {
    let weight = app.review_reference_weight();
    faces(app, character)
        .into_iter()
        .map(|face| {
            let result = character
                .ok_or_else(|| "No Unicode character for this glyph".to_string())
                .and_then(|character| face.drawing(character, weight, app.font.units_per_em()));
            let label = if face.weight(weight) == weight {
                face.label.clone()
            } else {
                format!(
                    "{} · {} (nearest supplied)",
                    face.label,
                    face.weight(weight)
                )
            };
            match result {
                Ok((outline, advance)) => Card {
                    label,
                    drawing: Some(ReviewDrawing {
                        outline: Arc::new(outline),
                        advance,
                    }),
                    error: None,
                },
                Err(error) => Card {
                    label,
                    drawing: None,
                    error: Some(error),
                },
            }
        })
        .collect()
}

pub(super) fn specimens(
    app: &Workspace,
    pal: &Palette,
    comparison: ReviewComparison,
    character: Option<char>,
) -> impl WidgetView<Workspace> + use<> {
    let references = cards(app, character);
    // Include the hidden revision as well: Toggle never changes scale or reference positions.
    let bounds = references
        .iter()
        .filter_map(|card| card.drawing.as_ref())
        .fold(
            comparison_bounds(&comparison.working, comparison.before.as_ref()),
            |bounds, drawing| bounds.union(comparison_bounds(drawing, None)),
        );
    let main = if app.review.mode == ReviewMode::Toggle || comparison.before.is_none() {
        let show_before = app.review.show_before && comparison.before.is_some();
        vec![Card {
            label: if show_before {
                comparison.left_caption
            } else {
                comparison.right_caption
            }
            .into(),
            drawing: Some(if show_before {
                comparison.before.unwrap_or(comparison.working)
            } else {
                comparison.working
            }),
            error: None,
        }]
    } else {
        vec![
            Card {
                label: comparison.left_caption.into(),
                drawing: comparison.before,
                error: None,
            },
            Card {
                label: comparison.right_caption.into(),
                drawing: Some(comparison.working),
                error: None,
            },
        ]
    };
    let mut rows = vec![main];
    let mut references = references.into_iter();
    while let Some(left) = references.next() {
        rows.push(
            [Some(left), references.next()]
                .into_iter()
                .flatten()
                .collect(),
        );
    }
    let rows: Vec<Box<AnyWidgetView<Workspace>>> = rows
        .into_iter()
        .map(|cards| {
            let captions: Vec<_> = cards
                .iter()
                .map(|card| {
                    sized_box(
                        column(
                            Region::List,
                            (
                                page::caption(pal, card.label.clone()),
                                card.error.clone().map(|error| recipes::prose(pal, error)),
                            ),
                        )
                        .gap(Space::None),
                    )
                    .dims(Dimensions::new(Dim::Fixed(Length::ZERO), Dim::Auto))
                    .flex(1.0)
                })
                .collect();
            let ink = pal.proof_ink();
            let annotation_keys: Vec<_> = cards
                .iter()
                .map(|card| {
                    card.drawing
                        .as_ref()
                        .map(|d| proof_pencil::card_key(app, d, &card.label))
                        .unwrap_or_default()
                })
                .collect();
            let drawings: Vec<_> = cards.into_iter().map(|card| card.drawing).collect();
            use crate::application::widgets::proof_pencil::{self, Mapping};
            let mapping = Mapping {
                keys: annotation_keys,
                bounds,
                paired: true,
                centered: drawings.len() == 1,
            };
            column(
                Region::List,
                (
                    row(Region::Inline, captions).gap(Length::px(design::COLUMN_GAP)),
                    sized_box(proof_pencil::proof_pencil(
                        canvas(move |_: &mut Workspace, _, scene, size: Size| {
                            let (left, right) = comparison_transforms(bounds, size, true);
                            let mut painter = Painter::new(scene);
                            for (index, drawing) in drawings.iter().enumerate() {
                                if let Some(drawing) = drawing {
                                    let transform = if drawings.len() == 1 {
                                        left.then_translate(
                                            ((size.width + design::COLUMN_GAP) / 4.0, 0.0).into(),
                                        )
                                    } else if index == 0 {
                                        left
                                    } else {
                                        right
                                    };
                                    painter.fill(&(transform * &*drawing.outline), ink).draw();
                                }
                            }
                        }),
                        mapping,
                        app.review.annotations.clone(),
                        app.review.pencil,
                        app.palette.proof_pencil_ink(),
                    ))
                    .dims(Dimensions::new(
                        Dim::Stretch,
                        Dim::Fixed(Length::px(design::REFERENCE_HEIGHT)),
                    )),
                ),
            )
            .gap(Space::None)
            .boxed()
        })
        .collect();
    sized_box(
        portal(column(Region::List, rows).gap(Length::px(design::SECTION_GAP)))
            .constrain_horizontal(true),
    )
    .dims(Dimensions::new(Dim::Stretch, Dim::Stretch))
}
