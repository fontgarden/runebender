// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Errors reported by Project's glyph and kerning interpolation APIs.

use std::fmt;

/// Why a requested outline, source list, or kerning value could not be interpolated.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum InterpolationError {
    /// The document contains no source to interpolate.
    MissingSource,
    /// The glyph name does not exist in the document.
    UnknownGlyph(String),
    /// The kerning location contains an unknown axis or a non-finite coordinate.
    InvalidKerningLocation,
    /// One source contains a non-finite kerning value.
    NonFiniteKerning,
    /// The variation model could not interpolate the requested source data.
    Model(String),
    /// The outline could not be evaluated from its layers or components.
    Outline {
        /// Glyph requested by the caller.
        glyph: String,
        /// Detail returned by the outline evaluator.
        reason: String,
    },
}

impl fmt::Display for InterpolationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingSource => formatter.write_str("document has no source"),
            Self::UnknownGlyph(glyph) => write!(formatter, "unknown glyph {glyph}"),
            Self::InvalidKerningLocation => {
                formatter.write_str("invalid kerning interpolation location")
            }
            Self::NonFiniteKerning => formatter.write_str("non-finite source kerning"),
            Self::Model(reason) | Self::Outline { reason, .. } => formatter.write_str(reason),
        }
    }
}

impl std::error::Error for InterpolationError {}

impl From<String> for InterpolationError {
    fn from(reason: String) -> Self {
        Self::Model(reason)
    }
}

impl From<InterpolationError> for String {
    fn from(error: InterpolationError) -> Self {
        error.to_string()
    }
}
