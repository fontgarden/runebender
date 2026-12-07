// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Text buffer behind the editor's Text tool.
//!
//! A `TextBuffer` holds a line of sorts, one `TextSort` per typed glyph
//! or line break, plus a cursor and an optional active sort that the
//! glyph editor opens.
//!
//! Each line reads left to right or right to left, either pinned by
//! the toolbar or detected from its first strong character. The
//! Unicode Bidirectional Algorithm splits a line into visual runs so
//! Latin inside Arabic keeps its own order. Sorts are shaped through
//! the font's own `features.fea` when it compiles, and through the
//! built-in Arabic joining rules in the `shaping` module otherwise.
//!
//! A sort stands for one typed character.
//! When shaping gives that character several glyphs, as a `ccmp` decomposition of a letter
//! into a skeleton and its dots does, the sort keeps every glyph of its cluster in the
//! shaper's order, each with its own advance and offsets; see [`TextBuffer::cluster_glyphs`].
//! Layout gives each glyph an item, hit testing and drawing see each glyph, and the caret,
//! the selection and deletion treat the cluster as one unit.
//! Any of the glyphs can be the one being edited; see [`TextBuffer::activate_cluster_glyph`].
//!
//! The Text tool does not use Parley for this, for three reasons.
//! Each sort draws the live outline and advance of a glyph that is being edited.
//! A sort can name a glyph that has no code point.
//! The line must shape before a compiled font exists.
//!
//! Kerning comes from a `TextKerningModel` that resolves pairs
//! through UFO `kern1` and `kern2` groups, and a manual kerning drag
//! writes a direct pair value back into that model. The `layout` and
//! `hit_test` methods place every sort in font units and map a point
//! back to a cursor position or a sort, which is what the Runebender
//! application draws and clicks on.

use crate::{font::model::kerning::lookup_kerning as lookup_xilem_kerning, text::joining};
use icu_properties::{CodePointMapData, props::BidiClass};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};
use unicode_bidi::{BidiInfo, Level};

use crate::text::shape::{
    ShapingFont, ShapingGlyph, ShapingSource, VerticalGlyphMetrics, VerticalShapingMetrics,
    log_shaping_failure,
};

mod bidi;
mod kerning;
mod layout;
mod shaping;

/// The direction a character forces on its line, if any.
///
/// Neutrals, such as digits, punctuation, and spaces, return `None`
/// so they never decide a line's direction on their own.
pub fn strong_direction(char: char) -> Option<TextDirection> {
    // The Unicode bidirectional class decides, so each right-to-left script counts and a
    // digit of any script is not a strong character.
    match CodePointMapData::<BidiClass>::new().get(char) {
        BidiClass::RightToLeft | BidiClass::ArabicLetter => Some(TextDirection::RightToLeft),
        BidiClass::LeftToRight => Some(TextDirection::LeftToRight),
        _ => None,
    }
}

/// Reading direction of a line or a bidi run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextDirection {
    /// Reads left to right, the default.
    #[default]
    LeftToRight,
    /// Reads right to left, as Arabic and Hebrew do.
    RightToLeft,
    /// Reads from top to bottom, with new columns added to the left.
    TopToBottom,
}

/// What a sort holds: a glyph with its metrics, or a line break.
#[derive(Debug, Clone, PartialEq)]
pub enum TextSortKind {
    /// A glyph slot. `name` is the glyph drawn, `codepoint` the character typed, if any, and `advance_width` its width in font units.
    Glyph {
        /// Name of the glyph drawn.
        name: String,
        /// The character typed to produce this sort, if any.
        codepoint: Option<char>,
        /// The glyph's advance width in font units.
        advance_width: f64,
    },
    /// A hard line break. It draws nothing and starts a new line.
    LineBreak,
}

/// One slot in the buffer: a glyph or a line break, with its editing state.
#[derive(Debug, Clone, PartialEq)]
pub struct TextSort {
    /// What this sort holds.
    pub kind: TextSortKind,
    /// True when this is the sort open in the glyph editor. Only one sort is active at a time.
    pub active: bool,
    /// Set by shaping when this character was folded into a ligature
    /// drawn by an earlier sort. See `TextSort::is_absorbed`.
    pub absorbed: bool,
}

/// Exact shaped occurrence and text settings captured from the editor's selected sort.
///
/// Glyph IDs are deliberately absent: they belong to one compiled font snapshot.
#[derive(Debug, Clone, PartialEq)]
pub struct TextProofSelection {
    /// Complete logical text shaped for the proof.
    pub text: String,
    /// Variation coordinates in the compiled font's normalized axis order.
    pub normalized_location: Vec<f64>,
    /// Direction used for this single supported shaping run.
    pub right_to_left: bool,
    /// OpenType feature overrides.
    pub features: Vec<(String, bool)>,
    /// Optional script override.
    pub script: Option<String>,
    /// Optional language override.
    pub language: Option<String>,
    /// Actual compiled-font name of the selected shaped glyph.
    pub glyph_name: String,
    /// UTF-8 byte offset of its shaping cluster.
    pub cluster: u32,
    /// Paint-order occurrence among glyphs with this name.
    pub occurrence: u32,
    /// Pen position before this occurrence in the captured shaped run, in font units.
    pub reference_pen_x: f64,
}

/// Result of `TextBuffer::layout`: every drawn sort placed in font units, plus the caret position.
#[derive(Debug, Clone, PartialEq)]
pub struct TextLayout {
    /// One entry per drawn sort. Line breaks and absorbed sorts have no item.
    pub items: Vec<TextLayoutItem>,
    /// Font-unit insertion boundaries along x in horizontal lines and y in vertical columns.
    pub caret_positions: Vec<f64>,
    /// Caret x in font units, at the edge the caret's line reads from when the line is empty.
    pub cursor_x: f64,
    /// Caret y in font units along the column or on the horizontal line baseline.
    pub cursor_y: f64,
}

/// Placement of one glyph of a sort in a layout.
///
/// A sort usually draws one glyph.
/// When shaping gives one character several glyphs, such as a `ccmp` decomposition of a
/// letter into a skeleton and its dots, each glyph has its own item with the same `index`;
/// `cluster_glyph` tells them apart.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextLayoutItem {
    /// Index of the sort in the buffer.
    pub index: usize,
    /// `None` for the sort's own glyph, the one [`TextSort::glyph_name`] names.
    /// `Some(position)` for another glyph of the sort's cluster, at that position of
    /// [`TextBuffer::cluster_glyphs`].
    pub cluster_glyph: Option<usize>,
    /// Origin x of the positioned glyph in font units.
    pub x: f64,
    /// Origin y of the positioned glyph in font units.
    pub y: f64,
    /// Shaped advance along the line's reading direction.
    pub advance_width: f64,
    /// The sort's unkerned frame width at this location.
    pub nominal_width: f64,
    /// Signed distance from the preceding visual sort's nominal edge, within its run.
    pub spacing_before: f64,
    /// The advance cell of a top-to-bottom glyph in Y-up font coordinates.
    pub vertical_cell: Option<kurbo::Rect>,
}

/// One stretch of a line at a single bidi embedding level.
#[derive(Debug, Clone, PartialEq)]
struct VisualRun {
    /// The run reads right to left.
    rtl: bool,
    /// Its sorts, in logical order.
    sorts: Vec<usize>,
    /// The same sorts in the order they are drawn, left to right.
    drawn: Vec<usize>,
}

impl VisualRun {
    fn new(rtl: bool, sorts: Vec<usize>) -> Self {
        let mut drawn = sorts.clone();
        if rtl {
            drawn.reverse();
        }
        Self { rtl, sorts, drawn }
    }

    fn visual_order(&self) -> &[usize] {
        &self.drawn
    }
}

/// Kerning between two glyphs placed next to each other on screen.
/// Pairs are stored in logical order, so inside a right-to-left run the
/// glyph drawn first is the second half of the pair.
fn kern_between(
    buffer: &TextBuffer,
    previous: Option<&str>,
    current: Option<&str>,
    rtl: bool,
) -> f64 {
    // A complete font already applied variable GPOS kerning during shaping.
    if buffer.compiled_font.is_some() {
        return 0.0;
    }
    let Some((previous, current)) = previous.zip(current) else {
        return 0.0;
    };
    if rtl {
        buffer.lookup_kerning(current, previous)
    } else {
        buffer.lookup_kerning(previous, current)
    }
}

/// Result of `TextBuffer::hit_test`: where a click lands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextHit {
    /// Cursor position the click maps to, as a boundary index between sorts.
    pub cursor: usize,
    /// The sort whose box contains the point, if any.
    pub active_sort: Option<usize>,
    /// The glyph of that sort's cluster whose box contains the point, as
    /// [`TextLayoutItem::cluster_glyph`] names it.
    pub cluster_glyph: Option<usize>,
}

/// One glyph that shaping gave a sort, in the order of the shaper's output.
#[derive(Debug, Clone, PartialEq)]
pub struct ClusterGlyph {
    /// The glyph name.
    pub name: String,
    /// The advance after positioning, in font units.
    pub advance: f64,
    /// Horizontal offset from the pen position, in font units.
    pub x_offset: f64,
    /// Vertical offset from the baseline, in font units.
    pub y_offset: f64,
}

/// Result of `TextBuffer::activate_sort_at`: the sort that was activated and where it sits.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextSortActivation {
    /// Index of the activated sort in the buffer.
    pub index: usize,
    /// Left edge of the sort in the layout, in font units.
    pub x: f64,
    /// Baseline y of the sort's line.
    pub y: f64,
}

/// Kerning pairs and groups for one master, in UFO terms.
///
/// Pairs may name glyphs or `public.kern1` and `public.kern2` groups. Lookup tries the glyph pair first, then falls back through the groups.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
pub struct TextKerningModel {
    #[serde(default)]
    groups: HashMap<String, Vec<String>>,
    #[serde(default, rename = "leftGroups")]
    left_groups: HashMap<String, String>,
    #[serde(default, rename = "rightGroups")]
    right_groups: HashMap<String, String>,
    #[serde(default)]
    kerning: HashMap<String, HashMap<String, f64>>,
}

/// What the buffer knows about a master's glyphs: codepoint map, advance widths, optional SVG outlines, the feature file, and units per em.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct TextGlyphInventory {
    #[serde(default)]
    unicode: HashMap<u32, String>,
    #[serde(default)]
    widths: HashMap<String, f64>,
    #[serde(default)]
    outlines: HashMap<String, String>,
    #[serde(default)]
    heights: HashMap<String, f64>,
    #[serde(skip)]
    vertical_metrics: VerticalShapingMetrics,
    /// The master's features.fea. Empty means shape with the built-in
    /// joining rules instead of the font's own.
    #[serde(default)]
    features: String,
    #[serde(default = "default_units_per_em")]
    units_per_em: f64,
}

fn default_units_per_em() -> f64 {
    1000.0
}

impl TextGlyphInventory {
    /// Replace a preview advance, including unencoded glyphs positioned without shaping.
    pub fn set_advance(&mut self, name: String, advance: f64) {
        self.widths.insert(name, advance);
    }

    /// The advance width of a glyph, when the inventory has it.
    pub fn advance(&self, name: &str) -> Option<f64> {
        self.widths.get(name).copied()
    }

    /// Whether the active source encodes this character on any glyph.
    pub fn covers(&self, character: char) -> bool {
        self.unicode.contains_key(&u32::from(character))
    }

    fn has_glyph(&self, name: &str) -> bool {
        self.widths.contains_key(name) || self.outlines.contains_key(name)
    }

    /// Build the inventory straight from a norad font (native hosts;
    /// the web host builds the same thing as JSON). Outlines stay
    /// empty: native hosts draw from their live paths, and shaping
    /// never looks at outlines.
    #[cfg(test)]
    pub fn from_font(font: &norad::Font) -> Self {
        let mut unicode = HashMap::new();
        let mut widths = HashMap::new();
        let mut heights = HashMap::new();
        for glyph in font.default_layer().iter() {
            let name = glyph.name().to_string();
            for c in glyph.codepoints.iter() {
                unicode.entry(c as u32).or_insert_with(|| name.clone());
            }
            if glyph.height > 0.0 {
                heights.insert(name.clone(), glyph.height);
            }
            widths.insert(name, glyph.width);
        }
        Self {
            unicode,
            widths,
            heights,
            vertical_metrics: VerticalShapingMetrics::default(),
            outlines: HashMap::new(),
            // The file plus the mark features its anchors imply, so a
            // mark typed after a base lands where the built font puts it.
            features: crate::text::features::with_generated(font),
            units_per_em: font
                .font_info
                .units_per_em
                .map(|v| v.as_f64())
                .unwrap_or_else(default_units_per_em),
        }
    }

    /// Build the native text inventory from one canonical document source.
    pub fn from_project(
        project: &crate::font::project::Project,
        source: crate::font::variable::SourceId,
    ) -> Option<Self> {
        let layer_id = project.document_source(source)?.default_layer();
        let info = project.document_font_info(source)?;
        let mut vertical_metrics = VerticalShapingMetrics::from_font_info(info);
        let mut unicode = HashMap::new();
        let mut widths = HashMap::new();
        let mut heights = HashMap::new();
        for name in project.glyph_names() {
            let Some(layer) = project.document_layer(name, &layer_id) else {
                continue;
            };
            for codepoint in layer.codepoints() {
                unicode
                    .entry(u32::from(codepoint))
                    .or_insert_with(|| name.to_owned());
            }
            if layer.height() > 0.0 {
                heights.insert(name.to_owned(), layer.height());
            }
            widths.insert(name.to_owned(), layer.width());
            if let Some(metric) = VerticalGlyphMetrics::from_layer(project, name, &layer_id, layer)
            {
                vertical_metrics.glyphs.insert(name.to_owned(), metric);
            }
        }
        Some(Self {
            unicode,
            widths,
            heights,
            vertical_metrics,
            outlines: HashMap::new(),
            features: crate::text::features::with_generated_project(project, source)?,
            units_per_em: info.metrics.resolved().units_per_em,
        })
    }
}

impl TextGlyphInventory {
    /// Read the advance widths of `glyphs` again from one canonical document source.
    ///
    /// This is the whole update after layer edits that changed neither code points nor the
    /// anchors and components that generated mark features are made from.
    /// Returns `None`, leaving the inventory unchanged, when a glyph or the source is missing.
    pub fn refresh_widths<'a>(
        &mut self,
        project: &crate::font::project::Project,
        source: crate::font::variable::SourceId,
        glyphs: impl IntoIterator<Item = &'a str>,
    ) -> Option<()> {
        let layer_id = project.document_source(source)?.default_layer();
        let widths = glyphs
            .into_iter()
            .map(|name| Some((name, project.document_layer(name, &layer_id)?.width())))
            .collect::<Option<Vec<_>>>()?;
        for (name, width) in widths {
            self.widths.insert(name.to_owned(), width);
        }
        Some(())
    }
}

impl TextKerningModel {
    /// Build the kerning model from a norad font's groups and
    /// kerning.plist (native hosts; the web host sends JSON).
    #[cfg(test)]
    pub fn from_font(font: &norad::Font) -> Self {
        let mut groups = HashMap::new();
        let mut left_groups = HashMap::new();
        let mut right_groups = HashMap::new();
        for (name, members) in font.groups.iter() {
            let members: Vec<String> = members.iter().map(|m| m.to_string()).collect();
            // UFO names groups by pair position: kern1 is the first
            // glyph's right edge, kern2 the second glyph's left edge.
            if name.starts_with("public.kern1.") {
                for member in &members {
                    right_groups.insert(member.clone(), name.to_string());
                }
            } else if name.starts_with("public.kern2.") {
                for member in &members {
                    left_groups.insert(member.clone(), name.to_string());
                }
            }
            groups.insert(name.to_string(), members);
        }
        let kerning = font
            .kerning
            .iter()
            .map(|(first, pairs)| {
                (
                    first.to_string(),
                    pairs
                        .iter()
                        .map(|(second, value)| (second.to_string(), *value))
                        .collect(),
                )
            })
            .collect();
        Self {
            groups,
            left_groups,
            right_groups,
            kerning,
        }
    }

    /// Build the native text kerning model from canonical source metadata.
    pub fn from_project(
        project: &crate::font::project::Project,
        source: crate::font::variable::SourceId,
    ) -> Option<Self> {
        let metadata = project.document_font_metadata(source)?;
        let mut groups = HashMap::new();
        let mut left_groups = HashMap::new();
        let mut right_groups = HashMap::new();
        for (name, source_members) in metadata.groups() {
            let members = source_members.clone();
            if name.starts_with("public.kern1.") {
                for member in &members {
                    right_groups.insert(member.clone(), name.clone());
                }
            } else if name.starts_with("public.kern2.") {
                for member in &members {
                    left_groups.insert(member.clone(), name.clone());
                }
            }
            groups.insert(name.clone(), members);
        }
        let mut kerning: HashMap<String, HashMap<String, f64>> = HashMap::new();
        for (left, right, value) in metadata.kerning_pairs() {
            kerning
                .entry(left.as_raw_name().to_owned())
                .or_default()
                .insert(right.as_raw_name().to_owned(), value);
        }
        Some(Self {
            groups,
            left_groups,
            right_groups,
            kerning,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct ManualKerningSession {
    sort_index: usize,
    start_x: f64,
    original_value: f64,
    current_offset: f64,
}

impl TextSort {
    /// Make an inactive glyph sort with the given name, typed character, and advance width.
    pub fn glyph(name: impl Into<String>, codepoint: Option<char>, advance_width: f64) -> Self {
        Self {
            kind: TextSortKind::Glyph {
                name: name.into(),
                codepoint,
                advance_width,
            },
            active: false,
            absorbed: false,
        }
    }

    /// Make an inactive line-break sort.
    pub fn line_break() -> Self {
        Self {
            kind: TextSortKind::LineBreak,
            active: false,
            absorbed: false,
        }
    }

    /// True when shaping folded this character into a ligature drawn
    /// by an earlier sort, like the alef of lam-alef. It keeps its
    /// place in the buffer so editing and the cursor still see the
    /// character, but it draws nothing and takes no width.
    pub fn is_absorbed(&self) -> bool {
        self.absorbed
    }

    /// The glyph this sort draws, or `None` for a line break.
    pub fn glyph_name(&self) -> Option<&str> {
        match &self.kind {
            TextSortKind::Glyph { name, .. } => Some(name),
            TextSortKind::LineBreak => None,
        }
    }
}

/// Cache slot for the compiled shaping font. Derived state: equality and
/// cloning ignore it.
#[derive(Debug, Default)]
struct ShapingFontCache(Mutex<Option<Option<Arc<ShapingFont>>>>);

/// The glyphs that shaping gave one sort, when they are more than its own glyph at the pen.
#[derive(Debug, Clone, PartialEq)]
struct ShapedCluster {
    /// Every glyph of the cluster in the order of the shaper's output, which is visual order.
    glyphs: Vec<ClusterGlyph>,
    /// The position of the sort's own glyph: the first glyph in logical order.
    own: usize,
}

impl ShapedCluster {
    fn own_offset(&self) -> (f64, f64) {
        self.glyphs
            .get(self.own)
            .map_or((0.0, 0.0), |glyph| (glyph.x_offset, glyph.y_offset))
    }
}

/// What shaping gave each sort beyond its own glyph at the pen, by sort index: a mark's
/// offset onto its base's anchor, and the other glyphs of a cluster.
/// Sorts that shaping did not move and gave one glyph have no entry.
/// Derived from the sorts and the font, so it is skipped by `PartialEq`; a clone keeps it,
/// because it is right for the cloned sorts.
/// An edit of the sorts clears it until the next shaping, so no glyph is drawn for a sort
/// that has moved.
#[derive(Debug, Default, Clone)]
struct ShapedClusters(HashMap<usize, ShapedCluster>);

impl PartialEq for ShapedClusters {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Clone for ShapingFontCache {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl PartialEq for ShapingFontCache {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl ShapingFontCache {
    fn get(&self) -> Option<Option<Arc<ShapingFont>>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn set(&self, value: Option<Arc<ShapingFont>>) {
        *self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(value);
    }

    fn clear(&self) {
        *self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }
}

/// Bidi runs already worked out for a stretch of the buffer, keyed by
/// what they were worked out from. Derived state: equality and cloning
/// ignore it, the same as the shaping font.
///
/// Without this the whole buffer is re-analysed on every frame, which at
/// a page of text costs more than drawing it.
#[derive(Debug, Default)]
struct BidiRunCache(Mutex<HashMap<BidiKey, Arc<Vec<VisualRun>>>>);

/// What a cached set of runs was computed from: the stretch of sorts,
/// the base direction, and a hash of the characters in it.
type BidiKey = (usize, usize, bool, u64);

/// Enough entries for the lines of a long text plus the preview's
/// groups; cleared wholesale rather than aged, since a buffer edit
/// invalidates nearly all of them anyway.
const BIDI_CACHE_LIMIT: usize = 256;

impl Clone for BidiRunCache {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl PartialEq for BidiRunCache {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

#[derive(Debug, Clone, PartialEq)]
/// A line of sorts under edit: the text, its cursor, direction, kerning, and cached shaping.
/// This is the model behind the text tool; it owns no rendering.
pub struct TextBuffer {
    sorts: Vec<TextSort>,
    cursor: usize,
    /// Fixed boundary of a keyboard-extended selection. The cursor is
    /// its moving boundary; equal boundaries mean no selection.
    selection_anchor: Option<usize>,
    active_sort: Option<usize>,
    /// Base direction when the user has picked one explicitly.
    direction: TextDirection,
    /// True until the toolbar sets a direction: each line then follows
    /// its own first strong character, which is what lets a Latin line
    /// and an Arabic line share a buffer.
    auto_direction: bool,
    /// Shared with the host, which hands the same model to every buffer it makes.
    /// A buffer that changes its own copy clones it first.
    kerning: Arc<TextKerningModel>,
    glyph_inventory: Arc<TextGlyphInventory>,
    drag_gap: Option<(usize, f64)>,
    manual_kerning: Option<ManualKerningSession>,
    /// Preview feature overrides handed to the shaper.
    feature_overrides: Vec<(String, bool)>,
    /// Explicit shaping script (ISO 15924 tag) and language (BCP 47)
    /// for the whole session; None keeps direction-derived defaults.
    script_override: Option<String>,
    language_override: Option<String>,
    /// Font compiled from the inventory + features.fea, built on first
    /// use and dropped whenever the inventory changes. The inner `None`
    /// means the compile failed, which is the normal state mid-edit.
    ///
    /// Derived from the inventory, so it is skipped by `PartialEq` and
    /// `Clone` starts empty: two buffers with the same text are equal
    /// whether or not either has compiled its font yet.
    shaping_font: ShapingFontCache,
    compiled_font: Option<Arc<Vec<u8>>>,
    normalized: Vec<f64>,
    /// The positioning and the other glyphs of a cluster that shaping gave each sort,
    /// applied by `layout`.
    shaped: ShapedClusters,
    /// The glyph of the active sort's cluster that is being edited, as
    /// [`TextLayoutItem::cluster_glyph`] names it; `None` for the sort's own glyph.
    active_cluster_glyph: Option<usize>,
    /// Bidi runs per stretch of text. Derived from the sorts, so it is
    /// skipped by `PartialEq` and starts empty on clone.
    bidi_runs: BidiRunCache,
}

impl Default for TextBuffer {
    fn default() -> Self {
        Self {
            sorts: Vec::new(),
            cursor: 0,
            selection_anchor: None,
            active_sort: None,
            direction: TextDirection::default(),
            // Detect per line until the toolbar pins a direction.
            auto_direction: true,
            kerning: Arc::default(),
            glyph_inventory: Arc::default(),
            drag_gap: None,
            manual_kerning: None,
            feature_overrides: Vec::new(),
            script_override: None,
            language_override: None,
            shaping_font: ShapingFontCache::default(),
            compiled_font: None,
            normalized: Vec::new(),
            shaped: ShapedClusters::default(),
            active_cluster_glyph: None,
            bidi_runs: BidiRunCache::default(),
        }
    }
}

impl TextBuffer {
    /// Supply the full compiled document for variable advances and GPOS.
    /// The bytes remain shared; changing coordinates does not recompile the font.
    pub fn set_compiled_font(&mut self, font: Option<Arc<Vec<u8>>>, normalized: Vec<f64>) {
        if self.compiled_font != font || self.normalized != normalized {
            self.compiled_font = font;
            self.normalized = normalized;
            self.shaping_font.clear();
        }
    }

    /// Where shaping moved a sort from its pen position, in font units:
    /// a mark's offset onto its base. Zero for anything shaping did not
    /// move. `layout` already applies it.
    pub fn shaped_offset(&self, index: usize) -> (f64, f64) {
        self.shaped
            .0
            .get(&index)
            .map_or((0.0, 0.0), ShapedCluster::own_offset)
    }

    /// Every glyph that shaping gave the sort at `index`, in the order of the shaper's output,
    /// which is visual order.
    ///
    /// A sort that shaping gave one glyph has an empty list: it draws its own glyph, the one
    /// [`TextSort::glyph_name`] names, at [`Self::shaped_offset`].
    /// A sort with several glyphs, such as a letter that `ccmp` decomposes into a skeleton and
    /// a dot mark, lists them all; its own glyph is the first in logical order.
    pub fn cluster_glyphs(&self, index: usize) -> &[ClusterGlyph] {
        self.shaped
            .0
            .get(&index)
            .filter(|cluster| cluster.glyphs.len() > 1)
            .map_or(&[], |cluster| cluster.glyphs.as_slice())
    }

    /// The name of the glyph that a layout item draws.
    pub fn item_glyph_name(&self, item: &TextLayoutItem) -> Option<&str> {
        self.glyph_name_at(item.index, item.cluster_glyph)
    }

    /// The shaped glyph at a sort and cluster position, as returned by hit testing.
    pub fn glyph_name_at(&self, index: usize, cluster_glyph: Option<usize>) -> Option<&str> {
        match cluster_glyph {
            None => self.sort(index)?.glyph_name(),
            Some(position) => self
                .cluster_glyphs(index)
                .get(position)
                .map(|glyph| glyph.name.as_str()),
        }
    }

    /// The glyph of the active sort's cluster that is being edited, as
    /// [`TextLayoutItem::cluster_glyph`] names it; `None` for the sort's own glyph.
    pub fn active_cluster_glyph(&self) -> Option<usize> {
        self.active_cluster_glyph.filter(|position| {
            self.active_sort
                .is_some_and(|active| self.cluster_glyphs(active).len() > *position)
        })
    }

    /// The name of the glyph that is being edited: the active sort's own glyph, or the glyph
    /// of its cluster that [`Self::activate_cluster_glyph`] chose.
    pub fn active_glyph_name(&self) -> Option<&str> {
        self.glyph_name_at(self.active_sort?, self.active_cluster_glyph())
    }

    /// Make the sort at `index` the active one, editing the glyph of its cluster at
    /// `cluster_glyph`, or its own glyph for `None`.
    /// Returns false, changing nothing, when the index is out of range, the sort is a line
    /// break, or the cluster has no glyph at that position.
    pub fn activate_cluster_glyph(&mut self, index: usize, cluster_glyph: Option<usize>) -> bool {
        if cluster_glyph.is_some_and(|position| position >= self.cluster_glyphs(index).len()) {
            return false;
        }
        if !self.activate_sort(index) {
            return false;
        }
        // The sort's own glyph is named by `None`, whatever its position in the cluster.
        self.active_cluster_glyph = cluster_glyph.filter(|position| {
            self.shaped
                .0
                .get(&index)
                .is_none_or(|cluster| cluster.own != *position)
        });
        true
    }

    /// The sort and the glyph of its cluster that draw `name`: the first sort whose own glyph
    /// it is, or else the first cluster that has it.
    pub fn find_glyph(&self, name: &str) -> Option<(usize, Option<usize>)> {
        if let Some(index) = self
            .sorts
            .iter()
            .position(|sort| sort.glyph_name() == Some(name))
        {
            return Some((index, None));
        }
        self.shaped
            .0
            .iter()
            .filter(|(_, cluster)| cluster.glyphs.len() > 1)
            .filter_map(|(index, cluster)| {
                let position = cluster.glyphs.iter().position(|glyph| glyph.name == name)?;
                (position != cluster.own).then_some((*index, Some(position)))
            })
            .min()
    }

    /// Make an empty buffer with no glyphs, no kerning, and per-line direction detection on.
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of sorts in the buffer, line breaks included.
    pub fn len(&self) -> usize {
        self.sorts.len()
    }

    /// True when the buffer holds no sorts.
    pub fn is_empty(&self) -> bool {
        self.sorts.is_empty()
    }

    /// Caret position as a boundary index: `0` is before the first sort, `len()` is after the last.
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Selected logical sort range, independent of its visual bidi order.
    pub fn selection_range(&self) -> Option<std::ops::Range<usize>> {
        let anchor = self.selection_anchor?;
        (anchor != self.cursor).then_some(anchor.min(self.cursor)..anchor.max(self.cursor))
    }

    /// The complete logical text, preserving line breaks and typed Unicode
    /// rather than shaped glyph names.
    pub fn text(&self) -> String {
        self.text_in_range(0..self.sorts.len())
    }

    /// The selected logical text, preserving line breaks and typed Unicode
    /// rather than shaped glyph names. Returns `None` without a selection.
    pub fn selected_text(&self) -> Option<String> {
        Some(self.text_in_range(self.selection_range()?))
    }

    fn text_in_range(&self, range: std::ops::Range<usize>) -> String {
        self.sorts[range]
            .iter()
            .filter_map(|sort| match &sort.kind {
                TextSortKind::Glyph { codepoint, .. } => *codepoint,
                TextSortKind::LineBreak => Some('\n'),
            })
            .collect()
    }

    /// Select a logical sort range, clamped to the buffer. Equal or
    /// reversed endpoints clear the selection and leave the caret at
    /// the clamped end.
    pub fn select_range(&mut self, start: usize, end: usize) {
        let start = start.min(self.sorts.len());
        let end = end.min(self.sorts.len());
        self.cursor = end;
        self.selection_anchor = (start < end).then_some(start);
    }

    /// Index of the sort open in the glyph editor, if any.
    pub fn active_sort(&self) -> Option<usize> {
        self.active_sort
    }

    /// The sort at `index`, or `None` when the index is out of range.
    pub fn sort(&self, index: usize) -> Option<&TextSort> {
        self.sorts.get(index)
    }

    /// Capture one selected, compiled-font-shaped occurrence for a single-run proof.
    ///
    /// Multiple selections, line breaks, manual-name sorts, mixed bidi text and absorbed
    /// characters cannot be represented by the current proof shaper's one-run recipe.
    pub fn proof_selection(&self) -> Result<TextProofSelection, String> {
        if self.is_vertical() {
            return Err("the selected-occurrence proof requires horizontal text".into());
        }
        if self.compiled_font.is_none() {
            return Err("selected text has no compiled preview font".into());
        }
        if self.sorts.len() > 1024 {
            return Err("selected proof contains too many text sorts".into());
        }
        let selected = match self.selection_range() {
            Some(range) if range.len() == 1 => range.start,
            Some(_) => return Err("select exactly one shaped text sort for proof".into()),
            None => self.active_sort.ok_or("no shaped text sort is active")?,
        };
        let Some(sort) = self.sorts.get(selected) else {
            return Err("selected text sort is unavailable".into());
        };
        if sort.absorbed {
            return Err("selected character is absorbed into another shaped glyph".into());
        }
        // The glyph being edited can be another glyph of the sort's cluster.
        let expected_name = if self.active_sort == Some(selected) {
            self.active_glyph_name()
        } else {
            sort.glyph_name()
        };
        let Some(expected_name) = expected_name else {
            return Err("selected sort has no glyph name".into());
        };
        let mut text = String::new();
        let mut selected_cluster = None;
        let direction = self.resolved_line_direction(self.line_number_for_sort(selected));
        let mut strong_direction_seen = None;
        for (index, sort) in self.sorts.iter().enumerate() {
            let TextSortKind::Glyph {
                codepoint: Some(character),
                ..
            } = sort.kind
            else {
                return Err("proof text contains a line break or manual-name-only sort".into());
            };
            match strong_direction(character) {
                Some(strong)
                    if strong_direction_seen.is_some_and(|previous| previous != strong) =>
                {
                    return Err("mixed-direction text cannot be captured as one proof run".into());
                }
                Some(strong) => strong_direction_seen = Some(strong),
                None => {}
            }
            if index == selected {
                selected_cluster = Some(
                    u32::try_from(text.len())
                        .map_err(|_| "selected proof cluster exceeds the supported byte range")?,
                );
            }
            text.push(character);
            if text.len() > 4096 {
                return Err("selected proof exceeds 4096 UTF-8 bytes".into());
            }
        }
        let selected_cluster = selected_cluster.ok_or("selected text sort is unavailable")?;
        let font = self
            .shaping_font()
            .ok_or("selected text could not load its compiled shaping font")?;
        let shaped = font.shape_with_options(
            &text,
            direction == TextDirection::RightToLeft,
            &self.feature_overrides,
            self.script_override.as_deref(),
            self.language_override.as_deref(),
        )?;
        let mut named_occurrences = 0_u32;
        let mut match_occurrence = None;
        let mut pen: f64 = 0.0;
        let mut reference_pen_x = None;
        for glyph in shaped {
            if !glyph.x_advance.is_finite() || !pen.is_finite() {
                return Err("selected proof has non-finite glyph positioning".into());
            }
            if font.glyph_name(glyph.glyph_id) == Some(expected_name) {
                if glyph.cluster == selected_cluster {
                    if match_occurrence.is_some() {
                        return Err(
                            "selected cluster has multiple indistinguishable shaped glyphs".into(),
                        );
                    }
                    match_occurrence = Some(named_occurrences);
                    reference_pen_x = Some(pen);
                }
                named_occurrences += 1;
            }
            pen += glyph.x_advance;
        }
        let occurrence = match_occurrence
            .ok_or("selected sort does not match one glyph in the compiled proof run")?;
        let reference_pen_x = reference_pen_x.ok_or("selected proof pen is unavailable")?;
        Ok(TextProofSelection {
            text,
            normalized_location: self.normalized.clone(),
            right_to_left: direction == TextDirection::RightToLeft,
            features: self.feature_overrides.clone(),
            script: self.script_override.clone(),
            language: self.language_override.clone(),
            glyph_name: expected_name.to_owned(),
            cluster: selected_cluster,
            occurrence,
            reference_pen_x,
        })
    }

    /// Replace the name, codepoint, and advance width of the glyph sort at `index`.
    /// Returns false when the index is out of range or the sort is a line break.
    pub fn update_glyph(
        &mut self,
        index: usize,
        name: impl Into<String>,
        codepoint: Option<char>,
        advance_width: f64,
    ) -> bool {
        let Some(sort) = self.sorts.get_mut(index) else {
            return false;
        };
        let TextSortKind::Glyph {
            name: glyph_name,
            codepoint: glyph_codepoint,
            advance_width: glyph_advance_width,
        } = &mut sort.kind
        else {
            return false;
        };
        *glyph_name = name.into();
        *glyph_codepoint = codepoint;
        *glyph_advance_width = advance_width;
        // The sort now draws the glyph it names, at the offset shaping gave it, and none of the
        // other glyphs of its old cluster.
        if let Some(cluster) = self.shaped.0.get_mut(&index) {
            let (x_offset, y_offset) = cluster.own_offset();
            *cluster = ShapedCluster {
                glyphs: vec![ClusterGlyph {
                    name: glyph_name.clone(),
                    advance: advance_width,
                    x_offset,
                    y_offset,
                }],
                own: 0,
            };
        }
        true
    }

    /// Per-feature shaping overrides: (tag, on). Unlisted tags keep
    /// the shaper's defaults. Hosts drive this from preview toggles.
    pub fn set_feature_overrides(&mut self, overrides: Vec<(String, bool)>) {
        if self.feature_overrides != overrides {
            self.feature_overrides = overrides;
        }
    }

    /// The per-feature shaping overrides set by `set_feature_overrides`, as `(tag, on)` pairs.
    pub fn feature_overrides(&self) -> &[(String, bool)] {
        &self.feature_overrides
    }

    /// Shaping script/language overrides ("arab"/"ur"): language is
    /// what makes languagesystem-specific rules (locl for Urdu or
    /// Sindhi) fire in the preview.
    pub fn set_shaping_locale(&mut self, script: Option<String>, language: Option<String>) {
        self.script_override = script;
        self.language_override = language;
    }

    /// The script and language overrides set by `set_shaping_locale`, each `None` when unset.
    pub fn shaping_locale(&self) -> (Option<&str>, Option<&str>) {
        (
            self.script_override.as_deref(),
            self.language_override.as_deref(),
        )
    }

    /// Replace the whole glyph inventory, outlines included, and drop the cached shaping font so it is rebuilt on next use.
    pub fn set_glyph_inventory(&mut self, glyph_inventory: TextGlyphInventory) {
        self.set_shared_glyph_inventory(Arc::new(glyph_inventory));
    }

    /// Replace the whole glyph inventory with one shared between buffers, without copying it.
    pub fn set_shared_glyph_inventory(&mut self, glyph_inventory: Arc<TextGlyphInventory>) {
        self.glyph_inventory = glyph_inventory;
        // The complete shaper is invalidated by set_compiled_font instead.
        if self.compiled_font.is_none() {
            self.shaping_font.clear();
        }
    }

    /// Iterate over the sorts in logical order.
    pub fn iter(&self) -> impl Iterator<Item = &TextSort> {
        self.sorts.iter()
    }

    /// Insert the glyph mapped to `char` at the cursor, using the inventory's advance width.
    /// Returns false when the inventory has no glyph for the character. See `insert_character_with_active_advance`.
    pub fn insert_character(&mut self, char: char) -> bool {
        self.insert_character_with_active_advance(char, None)
    }

    /// Insert the inventory-mapped characters at the cursor and shape the finished text once.
    ///
    /// Returns the number inserted.
    /// Unmapped characters are skipped, just as with [`Self::insert_character`]; this does not
    /// synthesize line breaks.
    /// The first mapped character replaces any selection, and existing active sorts keep their
    /// identity as their indices shift.
    /// Empty or entirely unmapped text leaves the buffer unchanged.
    pub fn insert_characters(&mut self, text: &str) -> usize {
        let mut inserted = 0;
        for character in text.chars() {
            inserted += usize::from(self.insert_character_unshaped(character, None));
        }
        if inserted != 0 {
            self.shape_arabic_if_rtl();
        }
        inserted
    }

    /// Insert stored text at the cursor, with each line ending as a line break, and shape once.
    ///
    /// [`Self::text`] writes a line break as `\n`, so this is the function that restores a
    /// buffer from its stored text without joining its lines.
    /// `\r\n` and a lone `\r` count as one line ending.
    /// Unmapped characters are skipped, as with [`Self::insert_characters`].
    /// Returns the number of sorts inserted.
    pub fn insert_text(&mut self, text: &str) -> usize {
        let mut inserted = 0;
        let mut characters = text.chars().peekable();
        while let Some(character) = characters.next() {
            match character {
                '\r' | '\n' => {
                    if character == '\r' && characters.peek() == Some(&'\n') {
                        characters.next();
                    }
                    self.insert_line_break();
                    inserted += 1;
                }
                _ => inserted += usize::from(self.insert_character_unshaped(character, None)),
            }
        }
        if inserted != 0 {
            self.shape_arabic_if_rtl();
        }
        inserted
    }

    /// Insert the glyph mapped to `char` at the cursor as an inactive sort and advance the cursor.
    /// `active_advance_width` is the live width of the glyph being edited and wins over the inventory width, except for Arabic characters on an RTL line, which shaping will resize anyway.
    /// Reshapes around the insertion point. Returns false when the inventory has no glyph for the character.
    pub fn insert_character_with_active_advance(
        &mut self,
        char: char,
        active_advance_width: Option<f64>,
    ) -> bool {
        if !self.insert_character_unshaped(char, active_advance_width) {
            return false;
        }
        self.shape_arabic_around_if_rtl(self.cursor - 1);
        true
    }

    fn insert_character_unshaped(&mut self, char: char, active_advance_width: Option<f64>) -> bool {
        let Some(glyph_name) = self.glyph_inventory.unicode.get(&(char as u32)).cloned() else {
            return false;
        };
        self.delete_selected_sorts();
        let advance_width = active_advance_width
            .filter(|_| {
                self.cursor_direction() != TextDirection::RightToLeft || !joining::is_arabic(char)
            })
            .or_else(|| self.glyph_inventory.widths.get(&glyph_name).copied())
            .unwrap_or(500.0);
        self.insert_inactive_glyph(glyph_name, Some(char), advance_width);
        true
    }

    /// Remove every sort, reset the cursor, active sort, and manual kerning session, and go back to auto direction. The inventory and kerning model are kept.
    pub fn clear(&mut self) {
        self.sorts.clear();
        self.cursor = 0;
        self.selection_anchor = None;
        self.active_sort = None;
        self.manual_kerning = None;
        self.shaped.0.clear();
        self.direction = TextDirection::default();
        self.auto_direction = true;
    }

    /// Insert a glyph sort at the cursor, make it the active sort, and advance the cursor past it.
    /// Deactivates the previous active sort and ends any manual kerning session.
    pub fn insert_glyph(
        &mut self,
        name: impl Into<String>,
        codepoint: Option<char>,
        advance_width: f64,
    ) {
        self.delete_selected_sorts();
        self.manual_kerning = None;
        self.shaped.0.clear();
        if let Some(active) = self.active_sort
            && let Some(sort) = self.sorts.get_mut(active)
        {
            sort.active = false;
        }
        self.active_sort = None;
        let index = self.cursor;
        self.sorts
            .insert(index, TextSort::glyph(name, codepoint, advance_width));
        self.set_active_sort(Some(index));
        self.cursor += 1;
    }

    /// Insert a glyph sort at the cursor without activating it, and advance the cursor past it.
    /// The active sort index shifts right when it sits at or after the cursor. Ends any manual kerning session.
    pub fn insert_inactive_glyph(
        &mut self,
        name: impl Into<String>,
        codepoint: Option<char>,
        advance_width: f64,
    ) {
        self.insert_inactive_glyph_at_cursor(name, codepoint, advance_width);
    }

    /// Insert a line break at the cursor and advance the cursor past it.
    /// The active sort index shifts right when it sits at or after the cursor. Ends any manual kerning session.
    pub fn insert_line_break(&mut self) {
        self.delete_selected_sorts();
        self.manual_kerning = None;
        self.shaped.0.clear();
        let index = self.cursor;
        self.sorts.insert(self.cursor, TextSort::line_break());
        self.cursor += 1;
        if let Some(active) = self.active_sort
            && active >= index
        {
            self.active_sort = Some(active + 1);
        }
    }

    /// Backspace: remove the sort before the cursor and move the cursor back.
    /// Returns the removed sort, or `None` at the start of the buffer. Clears the active sort if it was removed, and ends any manual kerning session.
    pub fn delete_before_cursor(&mut self) -> Option<TextSort> {
        if let Some(deleted) = self.delete_selected_sorts() {
            return Some(deleted);
        }
        if self.cursor == 0 {
            return None;
        }
        self.manual_kerning = None;
        self.shaped.0.clear();
        let deleted_index = self.cursor - 1;
        let deleted = self.sorts.remove(deleted_index);
        self.cursor -= 1;
        self.adjust_active_after_delete(deleted_index);
        Some(deleted)
    }

    /// Forward delete: remove the sort at the cursor, leaving the cursor in place.
    /// Returns the removed sort, or `None` at the end of the buffer. Clears the active sort if it was removed, and ends any manual kerning session.
    pub fn delete_after_cursor(&mut self) -> Option<TextSort> {
        if let Some(deleted) = self.delete_selected_sorts() {
            return Some(deleted);
        }
        if self.cursor >= self.sorts.len() {
            return None;
        }
        self.manual_kerning = None;
        self.shaped.0.clear();
        let deleted = self.sorts.remove(self.cursor);
        self.adjust_active_after_delete(self.cursor);
        Some(deleted)
    }

    /// Move one boundary left on a horizontal line or up a vertical column.
    pub fn move_cursor_visual_left(&mut self) {
        if let Some(range) = self.selection_range() {
            self.cursor = self.selection_visual_edge(range, false);
            self.selection_anchor = None;
            return;
        }
        self.selection_anchor = None;
        self.step_cursor_visual_left();
    }

    /// Extend the selection one boundary left or up, following the inline axis.
    pub fn extend_selection_visual_left(&mut self) {
        self.begin_selection_extension();
        self.step_cursor_visual_left();
        self.finish_selection_extension();
    }

    fn step_cursor_visual_left(&mut self) {
        self.step_visual(false);
    }

    /// Move one boundary right on a horizontal line or down a vertical column.
    pub fn move_cursor_visual_right(&mut self) {
        if let Some(range) = self.selection_range() {
            self.cursor = self.selection_visual_edge(range, true);
            self.selection_anchor = None;
            return;
        }
        self.selection_anchor = None;
        self.step_cursor_visual_right();
    }

    /// Extend the selection one boundary right or down, following the inline axis.
    pub fn extend_selection_visual_right(&mut self) {
        self.begin_selection_extension();
        self.step_cursor_visual_right();
        self.finish_selection_extension();
    }

    fn step_cursor_visual_right(&mut self) {
        self.step_visual(true);
    }

    /// Move to another line or column while retaining the nearest inline position.
    /// A positive delta moves down through horizontal lines or left through vertical columns.
    /// Returns false when there is no line that way.
    pub fn move_cursor_vertically(&mut self, delta: i32, line_height: f64) -> bool {
        self.selection_anchor = None;
        self.move_cursor_vertically_inner(delta, line_height)
    }

    /// Extend the selection to the nearest visual caret on another line.
    pub fn extend_selection_vertically(&mut self, delta: i32, line_height: f64) -> bool {
        self.begin_selection_extension();
        let moved = self.move_cursor_vertically_inner(delta, line_height);
        self.finish_selection_extension();
        moved
    }

    fn move_cursor_vertically_inner(&mut self, delta: i32, line_height: f64) -> bool {
        let current_line = self.line_number_for_sort(self.cursor);
        let Ok(current) = i64::try_from(current_line) else {
            return false;
        };
        let target = current + i64::from(delta);
        let Ok(target) = usize::try_from(target) else {
            return false;
        };
        if target >= self.line_count() {
            return false;
        }
        let line_height = line_height.max(1.0);
        let layout = self.layout(line_height);
        let inline = layout.caret_positions[self.cursor];
        let (line_start, line_end) = self.line_range_for_number(target);
        self.cursor = self.nearest_cursor_for_line(inline, line_start, line_end, &layout);
        true
    }

    /// Home / End: the logical start or end of the caret's own line.
    pub fn move_cursor_to_line_edge(&mut self, to_end: bool) {
        self.selection_anchor = None;
        self.step_cursor_to_line_edge(to_end);
    }

    /// Extend the selection to the logical start or end of the caret's line.
    pub fn extend_selection_to_line_edge(&mut self, to_end: bool) {
        self.begin_selection_extension();
        self.step_cursor_to_line_edge(to_end);
        self.finish_selection_extension();
    }

    fn step_cursor_to_line_edge(&mut self, to_end: bool) {
        let line = self.line_number_for_sort(self.cursor);
        let (line_start, line_end) = self.line_range_for_number(line);
        self.cursor = if to_end { line_end } else { line_start };
    }

    /// Where a click puts the caret: the boundary between sorts nearest
    /// the point. Clicking a glyph's left half lands before it and its
    /// right half after it, rather than always landing after the glyph
    /// the way sort activation does.
    pub fn place_cursor_at(
        &mut self,
        x: f64,
        y: f64,
        line_height: f64,
        ascender: f64,
        descender: f64,
    ) -> usize {
        self.selection_anchor = None;
        let line_height = line_height.max(1.0);
        let layout = self.layout(line_height);
        let (line, inline) = self.line_at_point(x, y, line_height, ascender, descender);
        let (line_start, line_end) = self.line_range_for_number(line);
        self.cursor = self.nearest_cursor_for_line(inline, line_start, line_end, &layout);
        self.cursor
    }

    /// Move the cursor to a boundary index, clamped to `len()`.
    pub fn set_cursor(&mut self, cursor: usize) {
        self.selection_anchor = None;
        self.cursor = cursor.min(self.sorts.len());
    }

    /// Make the sort at `index` the active one and deactivate the previous active sort.
    /// Returns false, changing nothing, when the index is out of range or the sort is a line break.
    pub fn activate_sort(&mut self, index: usize) -> bool {
        if !matches!(
            self.sorts.get(index).map(|sort| &sort.kind),
            Some(TextSortKind::Glyph { .. })
        ) {
            return false;
        }
        self.set_active_sort(Some(index));
        self.active_cluster_glyph = None;
        true
    }

    /// Activate the sort whose box contains the point, using the same hit rules as `hit_test`.
    /// Returns the activated sort and its layout position, or `None` when no sort is under the point.
    pub fn activate_sort_at(
        &mut self,
        x: f64,
        y: f64,
        line_height: f64,
        ascender: f64,
        descender: f64,
    ) -> Option<TextSortActivation> {
        let layout = self.layout(line_height);
        let item = self.hit_sort_item_at(x, y, line_height, ascender, descender, &layout)?;
        self.activate_cluster_glyph(item.index, item.cluster_glyph)
            .then_some(TextSortActivation {
                index: item.index,
                x: item.x,
                y: item.y,
            })
    }

    fn set_active_sort(&mut self, active: Option<usize>) {
        if self.active_sort == active {
            return;
        }
        self.active_cluster_glyph = None;
        if let Some(previous) = self.active_sort
            && Some(previous) != active
            && let Some(sort) = self.sorts.get_mut(previous)
        {
            sort.active = false;
        }
        self.active_sort = None;
        if let Some(index) = active
            && let Some(sort) = self.sorts.get_mut(index)
        {
            sort.active = true;
            self.active_sort = Some(index);
        } else {
            self.active_sort = None;
        }
    }

    /// Open a glyph beside the one being edited: double-clicking a
    /// component should put its base glyph next to the current sort, not
    /// wherever the cursor happens to be sitting in the line.
    ///
    /// The new sort becomes the active one, so it is what gets edited.
    pub fn insert_glyph_after_active(
        &mut self,
        name: impl Into<String>,
        codepoint: Option<char>,
        advance_width: f64,
    ) -> usize {
        self.manual_kerning = None;
        self.shaped.0.clear();
        let index = match self.active_sort {
            Some(active) => (active + 1).min(self.sorts.len()),
            None => self.cursor,
        };
        self.sorts
            .insert(index, TextSort::glyph(name, codepoint, advance_width));
        if self.cursor >= index {
            self.cursor += 1;
        }
        if let Some(active) = self.active_sort
            && active >= index
        {
            self.active_sort = Some(active + 1);
        }
        self.set_active_sort(Some(index));
        self.cursor = index + 1;
        index
    }

    fn insert_inactive_glyph_at_cursor(
        &mut self,
        name: impl Into<String>,
        codepoint: Option<char>,
        advance_width: f64,
    ) {
        self.delete_selected_sorts();
        self.manual_kerning = None;
        self.shaped.0.clear();
        let index = self.cursor;
        self.sorts
            .insert(index, TextSort::glyph(name, codepoint, advance_width));
        self.cursor += 1;
        if let Some(active) = self.active_sort
            && active >= index
        {
            self.active_sort = Some(active + 1);
        }
    }

    fn step_cursor_left(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    fn step_cursor_right(&mut self) {
        self.cursor = (self.cursor + 1).min(self.sorts.len());
    }

    fn begin_selection_extension(&mut self) {
        self.selection_anchor.get_or_insert(self.cursor);
    }

    fn finish_selection_extension(&mut self) {
        if self.selection_anchor == Some(self.cursor) {
            self.selection_anchor = None;
        }
    }

    /// Remove the selected sorts and put the caret at the logical start.
    /// The first removed sort is returned so Backspace/Delete retain
    /// their existing changed/no-change contract.
    fn delete_selected_sorts(&mut self) -> Option<TextSort> {
        let range = self.selection_range()?;
        let first = self.sorts.get(range.start)?.clone();
        self.manual_kerning = None;
        self.shaped.0.clear();
        if let Some(active) = self.active_sort {
            if range.contains(&active) {
                self.set_active_sort(None);
            } else if active >= range.end {
                self.active_sort = Some(active - range.len());
            }
        }
        self.sorts.drain(range.clone());
        self.cursor = range.start;
        self.selection_anchor = None;
        Some(first)
    }

    fn adjust_active_after_delete(&mut self, deleted_index: usize) {
        let Some(active) = self.active_sort else {
            return;
        };
        if active == deleted_index {
            self.set_active_sort(None);
        } else if active > deleted_index {
            self.active_sort = Some(active - 1);
        }
    }
}

#[cfg(test)]
mod tests;
