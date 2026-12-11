// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Glyph categories for the grid-view filter sidebar.
//!
//! Eight buckets, using Unicode general categories with a glyph-name fallback.

use glyphs_reader::glyphdata::{Category, GlyphData};
use icu_properties::{CodePointMapData, props::GeneralCategory};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
/// A coarse glyph bucket used by the grid-view category filter.
pub enum GlyphCategory {
    #[default]
    /// Every glyph; no filtering.
    All,
    /// Unicode letters (`Lu`, `Ll`, `Lt`, `Lm`, `Lo`).
    Letter,
    /// Unicode numbers (`Nd`, `Nl`, `No`).
    Number,
    /// Unicode punctuation (all `P*` categories).
    Punctuation,
    /// Unicode symbols (`Sm`, `Sc`, `Sk`, `So`).
    Symbol,
    /// Combining and enclosing marks (`Mn`, `Mc`, `Me`).
    Mark,
    /// Space, line, and paragraph separators (`Zs`, `Zl`, `Zp`).
    Separator,
    /// Controls, formats, unassigned characters, and unrecognized glyph names.
    Other,
}

impl GlyphCategory {
    /// Classify a glyph using its primary Unicode scalar or its name.
    pub fn from_glyph(name: &str, codepoint: Option<char>) -> Self {
        if let Some(codepoint) = codepoint {
            return Self::from_codepoint(codepoint);
        }
        if name == ".notdef" {
            return Self::Other;
        }
        match GlyphData::default()
            .query(name, None)
            .map(|info| info.category)
        {
            Some(Category::Letter) => Self::Letter,
            Some(Category::Number) => Self::Number,
            Some(Category::Punctuation) => Self::Punctuation,
            Some(Category::Symbol) => Self::Symbol,
            Some(Category::Mark) => Self::Mark,
            Some(Category::Space | Category::Separator) => Self::Separator,
            _ => Self::Other,
        }
    }

    /// Returns the label shown in the sidebar for this category.
    pub fn display_name(&self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Letter => "Letter",
            Self::Number => "Number",
            Self::Punctuation => "Punctuation",
            Self::Symbol => "Symbol",
            Self::Mark => "Mark",
            Self::Separator => "Separator",
            Self::Other => "Other",
        }
    }

    /// Returns every category in sidebar display order, starting with `All`.
    pub fn all_categories() -> &'static [Self] {
        &[
            Self::All,
            Self::Letter,
            Self::Number,
            Self::Punctuation,
            Self::Symbol,
            Self::Mark,
            Self::Separator,
            Self::Other,
        ]
    }

    /// Map a Unicode codepoint to a `GlyphCategory`.
    ///
    /// Use [`Self::from_glyph`] for an entry that may lack a codepoint.
    pub fn from_codepoint(c: char) -> Self {
        match CodePointMapData::<GeneralCategory>::new().get(c) {
            GeneralCategory::UppercaseLetter
            | GeneralCategory::LowercaseLetter
            | GeneralCategory::TitlecaseLetter
            | GeneralCategory::ModifierLetter
            | GeneralCategory::OtherLetter => Self::Letter,

            GeneralCategory::DecimalNumber
            | GeneralCategory::LetterNumber
            | GeneralCategory::OtherNumber => Self::Number,

            GeneralCategory::ConnectorPunctuation
            | GeneralCategory::DashPunctuation
            | GeneralCategory::OpenPunctuation
            | GeneralCategory::ClosePunctuation
            | GeneralCategory::InitialPunctuation
            | GeneralCategory::FinalPunctuation
            | GeneralCategory::OtherPunctuation => Self::Punctuation,

            GeneralCategory::MathSymbol
            | GeneralCategory::CurrencySymbol
            | GeneralCategory::ModifierSymbol
            | GeneralCategory::OtherSymbol => Self::Symbol,

            GeneralCategory::NonspacingMark
            | GeneralCategory::SpacingMark
            | GeneralCategory::EnclosingMark => Self::Mark,

            GeneralCategory::SpaceSeparator
            | GeneralCategory::LineSeparator
            | GeneralCategory::ParagraphSeparator => Self::Separator,

            _ => Self::Other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_map_to_letter() {
        assert_eq!(GlyphCategory::from_codepoint('A'), GlyphCategory::Letter);
        assert_eq!(GlyphCategory::from_codepoint('z'), GlyphCategory::Letter);
        assert_eq!(GlyphCategory::from_codepoint('α'), GlyphCategory::Letter);
    }

    #[test]
    fn combining_double_caron_is_a_mark() {
        assert_eq!(
            GlyphCategory::from_codepoint('\u{1ACF}'),
            GlyphCategory::Mark
        );
    }

    #[test]
    fn digits_map_to_number() {
        assert_eq!(GlyphCategory::from_codepoint('0'), GlyphCategory::Number);
        assert_eq!(GlyphCategory::from_codepoint('9'), GlyphCategory::Number);
        assert_eq!(
            GlyphCategory::from_glyph("zero.tf", None),
            GlyphCategory::Number
        );
        assert_eq!(
            GlyphCategory::from_glyph("A.ss01", None),
            GlyphCategory::Letter
        );
        assert_eq!(
            GlyphCategory::from_glyph("comma.alt", None),
            GlyphCategory::Punctuation
        );
        assert_eq!(
            GlyphCategory::from_glyph(".notdef", None),
            GlyphCategory::Other
        );
        assert_eq!(
            GlyphCategory::from_glyph("zero.tf", Some('A')),
            GlyphCategory::Letter
        );
    }

    #[test]
    fn punct_and_symbol() {
        assert_eq!(
            GlyphCategory::from_codepoint('.'),
            GlyphCategory::Punctuation
        );
        assert_eq!(
            GlyphCategory::from_codepoint('('),
            GlyphCategory::Punctuation
        );
        assert_eq!(GlyphCategory::from_codepoint('+'), GlyphCategory::Symbol);
        assert_eq!(GlyphCategory::from_codepoint('$'), GlyphCategory::Symbol);
    }

    #[test]
    fn separators_and_other() {
        assert_eq!(GlyphCategory::from_codepoint(' '), GlyphCategory::Separator);
        // Control character → Other
        assert_eq!(
            GlyphCategory::from_codepoint('\u{0007}'),
            GlyphCategory::Other
        );
    }
}
