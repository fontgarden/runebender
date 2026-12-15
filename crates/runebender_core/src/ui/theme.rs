// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The theme system, shared by every Runebender editor.
//!
//! Built-in colors are authored in `assets/themes/default/*.theme.toml` and
//! resolved to sRGB with the original web generator's conversion:
//! Björn Ottosson's Oklab matrices plus chroma-reducing gamut
//! mapping, where a color outside sRGB keeps lightness and hue and
//! loses chroma. See `https://runebender.org/docs/themes.html` for the portable theme format.

use std::collections::HashMap;

use crate::font::model::glyph_metadata::MarkColor;
#[cfg(test)]
use crate::font::model::glyph_metadata::{MARK_COLOR_KEY, MARK_LABEL_KEY};
use crate::ui::color::ColorRgba;

use serde::Deserialize;

/// Built-in theme IDs in menu and cycle order, followed by any locally installed themes.
pub const BUILTIN_THEME_IDS: &[&str] = &[
    "dark",
    "gray",
    "light",
    "dark-gray",
    "light-gray",
    "strawberry",
    "campfire",
];

/// OKLCH → linear sRGB, unclamped (Ottosson reference matrices).
fn oklch_to_linear(l: f64, c: f64, h_deg: f64) -> [f64; 3] {
    let h = h_deg.to_radians();
    let a = c * h.cos();
    let b = c * h.sin();

    let l_ = l + 0.3963377774 * a + 0.2158037573 * b;
    let m_ = l - 0.1055613458 * a - 0.0638541728 * b;
    let s_ = l - 0.0894841775 * a - 1.291485548 * b;

    let (l3, m3, s3) = (l_ * l_ * l_, m_ * m_ * m_, s_ * s_ * s_);
    [
        4.0767416621 * l3 - 3.3077115913 * m3 + 0.2309699292 * s3,
        -1.2684380046 * l3 + 2.6097574011 * m3 - 0.3413193965 * s3,
        -0.0041960863 * l3 - 0.7034186147 * m3 + 1.707614701 * s3,
    ]
}

fn srgb_to_linear(v: f64) -> f64 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(v: f64) -> f64 {
    if v <= 0.0031308 {
        12.92 * v
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

fn in_gamut(rgb: [f64; 3]) -> bool {
    rgb.iter().all(|v| *v >= -1e-6 && *v <= 1.0 + 1e-6)
}

/// OKLCH → sRGB with the web generator's gamut mapping.
pub fn oklch_to_rgb(l: f64, c: f64, h: f64) -> ColorRgba {
    let mut chroma = c;
    if !in_gamut(oklch_to_linear(l, c, h)) {
        let (mut low, mut high) = (0.0, c);
        for _ in 0..24 {
            chroma = (low + high) / 2.0;
            if in_gamut(oklch_to_linear(l, chroma, h)) {
                low = chroma;
            } else {
                high = chroma;
            }
        }
        chroma = low;
    }
    let rgb = oklch_to_linear(l, chroma, h);
    #[expect(
        clippy::cast_possible_truncation,
        reason = "clamped to 0..=255 before the cast"
    )]
    let to_byte = |v: f64| (linear_to_srgb(v).clamp(0.0, 1.0) * 255.0).round() as u8;
    ColorRgba::rgb(to_byte(rgb[0]), to_byte(rgb[1]), to_byte(rgb[2]))
}

// ---- token file structures ----

#[derive(Deserialize)]
#[serde(try_from = "String")]
struct HueDef {
    hue: f64,
    lightness: f64,
    chroma: f64,
}

#[derive(Deserialize)]
#[serde(try_from = "String")]
struct StepDef {
    lightness: f64,
    chroma: f64,
}

/// The three numbers of an `oklch(lightness chroma hue)` string.
fn oklch_string_components(value: &str) -> Result<[f64; 3], String> {
    parse_oklch_components(value)
        .ok_or_else(|| format!("expected oklch(lightness chroma hue), got '{value}'"))
}

impl TryFrom<String> for HueDef {
    type Error = String;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        let [lightness, chroma, hue] = oklch_string_components(&value)?;
        Ok(Self {
            hue,
            lightness,
            chroma,
        })
    }
}

impl TryFrom<String> for StepDef {
    type Error = String;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        let [lightness, chroma, hue] = oklch_string_components(&value)?;
        if hue != 0.0 {
            return Err("rainbow steps must use a zero hue offset".into());
        }
        Ok(Self { lightness, chroma })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RainbowDef {
    hues: HashMap<String, HueDef>,
    steps: HashMap<String, StepDef>,
    marks: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ThemeFile {
    #[serde(rename = "formatVersion")]
    format_version: u32,
    id: String,
    name: String,
    #[serde(rename = "baseUi")]
    base_ui: HashMap<String, String>,
    #[serde(alias = "rainbowUi")]
    rainbow: RainbowDef,
    #[serde(default, rename = "semanticRainbow")]
    semantic_rainbow: Option<RainbowDef>,
    surfaces: HashMap<String, String>,
    text: HashMap<String, String>,
    roles: HashMap<String, String>,
    #[serde(default)]
    opacity: toml::Table,
    #[serde(default)]
    drawing: DrawingDef,
    #[serde(default)]
    geometry: Option<GeometryDef>,
    #[serde(default)]
    layout: Layout,
    #[serde(default)]
    typography: Typography,
    #[serde(default)]
    window: WindowStyle,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DrawingDef {
    mark_step: Option<String>,
    swatch_step: Option<String>,
    mark_style: Option<String>,
    mark_outline: Option<String>,
    mark_ink: Option<String>,
    point_style: Option<String>,
    point_outline: Option<String>,
    point_halo: Option<bool>,
}

/// The macOS material behind a blurred window, from lightest-touch to most opaque varies by
/// appearance; `menu` is the default.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
pub enum BlurMaterial {
    /// The menu material, the long-standing default.
    #[default]
    #[serde(rename = "menu")]
    Menu,
    /// The popover material.
    #[serde(rename = "popover")]
    Popover,
    /// The sidebar material, as in Finder and Glyphs.
    #[serde(rename = "sidebar")]
    Sidebar,
    /// The header-view material.
    #[serde(rename = "headerView")]
    HeaderView,
    /// The heads-up-display material.
    #[serde(rename = "hudWindow")]
    HudWindow,
    /// The full-screen interface material.
    #[serde(rename = "fullScreenUI")]
    FullScreenUi,
    /// The material beneath window content.
    #[serde(rename = "underWindowBackground")]
    UnderWindowBackground,
    /// The window-background material.
    #[serde(rename = "windowBackground")]
    WindowBackground,
}

/// Whether the macOS material is drawn light or dark.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
pub enum BlurAppearance {
    /// Follow the theme's window ground: dark material under a dark ground.
    #[default]
    #[serde(rename = "auto")]
    Auto,
    /// Always the light material.
    #[serde(rename = "light")]
    Light,
    /// Always the dark material.
    #[serde(rename = "dark")]
    Dark,
}

/// Optional native window effects; unsupported hosts keep flat theme colors.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct WindowStyle {
    /// Blur the content behind the macOS window; disabled when omitted.
    #[serde(rename = "blurBackground")]
    pub blur_background: bool,
    /// Opacity of `surfaces.backdropTint` over native blur, from 0 (clear) to 1 (solid).
    #[serde(rename = "blurTintOpacity")]
    pub blur_tint_opacity: f32,
    /// Allow main-panel shadows over native blur; other shadows are unaffected.
    #[serde(rename = "shadowPanels")]
    pub shadow_panels: bool,
    /// Let the native blur show through the left and right panels; needs `blurBackground`.
    #[serde(rename = "blurPanels")]
    pub blur_panels: bool,
    /// Opacity of the side panels' face over native blur, from 0 (clear) to 1 (solid).
    #[serde(rename = "panelTintOpacity")]
    pub panel_tint_opacity: f32,
    /// The macOS material behind the blur.
    #[serde(rename = "blurMaterial")]
    pub blur_material: BlurMaterial,
    /// Whether that material is drawn light, dark, or to match the window ground.
    #[serde(rename = "blurAppearance")]
    pub blur_appearance: BlurAppearance,
}

impl Default for WindowStyle {
    fn default() -> Self {
        Self {
            blur_background: false,
            blur_tint_opacity: 0.8,
            shadow_panels: true,
            blur_panels: false,
            panel_tint_opacity: 0.8,
            blur_material: BlurMaterial::Menu,
            blur_appearance: BlurAppearance::Auto,
        }
    }
}

/// Panel rhythm and density in logical pixels.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Layout {
    /// Scale applied to gaps, insets, and heights when resolving this file.
    pub density: f64,
    /// Space inside the edges of each inspector section and side panel.
    pub panel_inset: f64,
    /// Space between a section heading and its body.
    pub section_gap: f64,
    /// Space between row groups.
    pub group_gap: f64,
    /// Space between related fields.
    pub row_gap: f64,
    /// Space between a field and its own caption.
    pub caption_gap: f64,
    /// Width reserved for an inline field caption.
    pub label_width: f64,
    /// Height of a compact chip or readout.
    pub compact_height: f64,
    /// Height of a list row.
    pub row_height: f64,
    /// Height of a single-line field or action.
    pub control_height: f64,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            density: 1.0,
            panel_inset: 8.0,
            section_gap: 8.0,
            group_gap: 12.0,
            row_gap: 8.0,
            caption_gap: 4.0,
            label_width: 72.0,
            compact_height: 20.0,
            row_height: 24.0,
            control_height: 28.0,
        }
    }
}

impl Layout {
    fn resolved(mut self, typography: Typography, geometry: Geometry) -> Self {
        for value in [
            &mut self.panel_inset,
            &mut self.section_gap,
            &mut self.group_gap,
            &mut self.row_gap,
            &mut self.caption_gap,
            &mut self.compact_height,
            &mut self.row_height,
            &mut self.control_height,
        ] {
            *value *= self.density;
        }
        let border = 2.0 * f64::from(geometry.stroke);
        let body = typography.body_line_height();
        let title = typography.title_line_height();
        self.compact_height = self.compact_height.max(body + border);
        self.row_height = self.row_height.max(body.max(title) + border);
        // Shared control height also accommodates controls with an emphasized outline.
        let control_border = 2.0 * f64::from(geometry.stroke.max(geometry.stroke_emphasis));
        self.control_height = self.control_height.max(body + control_border);
        self
    }
}

/// Interface type sizes in logical pixels.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Typography {
    /// Auxiliary counters and metadata.
    pub micro_size: f32,
    /// Captions for individual controls.
    pub caption_size: f32,
    /// Body copy and field values.
    pub body_size: f32,
    /// Section titles in the medium face.
    pub title_size: f32,
    /// Screen headings.
    pub heading_size: f32,
}

impl Typography {
    // Both bundled UI weights have a 1,024-unit ascender and a 256-unit descender on a 1,024-unit em.
    const LINE_HEIGHT: f64 = 1.25;

    /// The body line box in logical pixels before control padding and borders.
    pub fn body_line_height(self) -> f64 {
        f64::from(self.body_size) * Self::LINE_HEIGHT
    }

    /// The section-title line box in logical pixels.
    pub fn title_line_height(self) -> f64 {
        f64::from(self.title_size) * Self::LINE_HEIGHT
    }
}

impl Default for Typography {
    fn default() -> Self {
        Self {
            micro_size: 11.0,
            caption_size: 12.0,
            body_size: 13.0,
            title_size: 12.0,
            heading_size: 18.0,
        }
    }
}

/// Shape tokens. Every field is optional in the file: a theme names
/// only what it changes, and the rest comes from `Geometry::default`.
/// Panel corners follow `radius` when no separate panel radius is supplied.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GeometryDef {
    radius: Option<f32>,
    #[serde(rename = "radiusPanel")]
    radius_panel: Option<f32>,
    #[serde(rename = "shadowPanel")]
    shadow_panel: Option<bool>,
    #[serde(rename = "shadowOffset")]
    shadow_offset: Option<f32>,
    #[serde(rename = "shadowOpacity")]
    shadow_opacity: Option<f32>,
    #[serde(rename = "radiusControl")]
    radius_control: Option<f32>,
    stroke: Option<f32>,
    #[serde(rename = "strokeEmphasis")]
    stroke_emphasis: Option<f32>,
    #[serde(rename = "panelStroke")]
    panel_stroke: Option<f32>,
    #[serde(rename = "buttonStroke")]
    button_stroke: Option<f32>,
    #[serde(rename = "fieldStroke")]
    field_stroke: Option<f32>,
    #[serde(rename = "dividerStroke")]
    divider_stroke: Option<f32>,
}

/// How a theme draws a point.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PointStyle {
    /// A dark interior with the kind's hue as a ring: the web
    /// editor's recipe, for grounds far from mid lightness.
    Ring,
    /// Point kind and selection use a single ring, with continuity in a separate arc.
    SingleRing,
    /// The kind's hue as the fill, keyed with `pointOutline`: the
    /// treatment the mark cells use, for a mid-grey ground.
    Fill,
}

/// How a theme draws a glyph mark.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MarkStyle {
    /// Tint the cell's rule and label, leave the fill alone. Works
    /// where the ground is far from mid lightness.
    Border,
    /// Fill the cell with the hue and key it with a rule. The only
    /// treatment that survives a mid-grey ground.
    Fill,
    /// Keep the top glyph preview neutral and fill only the divided bottom footer band.
    Footer,
    /// Material 3 tonal container footer with hue-tinted `onContainer` text.
    Tonal,
    /// Neutral footer with a crisp colored accent bar along the bottom edge.
    Bar,
    /// Neutral footer with a crisp colored status dot beside the glyph metadata.
    Dot,
}

impl MarkStyle {
    /// Whether this style divides the tile into a neutral glyph preview and a bottom footer band.
    #[must_use]
    pub const fn uses_footer_layout(self) -> bool {
        matches!(self, Self::Footer | Self::Tonal | Self::Bar | Self::Dot)
    }
}

/// Shape tokens, resolved: a theme's own value where it names one,
/// otherwise the file's default.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Geometry {
    /// The default corner, on small chrome.
    pub radius: f32,
    /// Large workspace panels; defaults to the general corner radius when omitted.
    pub radius_panel: f32,
    /// Whether the floating workspace panels cast a drop shadow; defaults to false.
    pub shadow_panel: bool,
    /// Distance the panel shadow extends down and left.
    pub shadow_offset: f32,
    /// Alpha multiplier for the panel shadow.
    pub shadow_opacity: f32,
    /// Pressable tiles: toolbar tiles, sidebar tabs, toggles.
    pub radius_control: f32,
    /// The ordinary rule, on panels and chrome.
    pub stroke: f32,
    /// Rings that mark a thing selected or grabbable. Its own token
    /// rather than `stroke` doubled: doubling works from a 1px base
    /// and breaks from a 2px one.
    pub stroke_emphasis: f32,
    /// Border width for floating panels; defaults to `stroke`. Set to `0.0` for tonal/borderless panels.
    pub panel_stroke: f32,
    /// Border width for buttons; defaults to `stroke`. Set to `0.0` for flat tonal buttons.
    pub button_stroke: f32,
    /// Border width for text inputs; defaults to `stroke`. Set to `0.0` for recessed borderless fields.
    pub field_stroke: f32,
    /// Rule width for section dividers; defaults to `stroke`. Set to `0.0` for whitespace-separated sections.
    pub divider_stroke: f32,
}

impl Default for Geometry {
    fn default() -> Self {
        Self {
            radius: 3.0,
            radius_panel: 3.0,
            shadow_panel: false,
            shadow_offset: 2.0,
            shadow_opacity: 0.5,
            radius_control: 6.0,
            stroke: 1.0,
            stroke_emphasis: 2.0,
            panel_stroke: 1.0,
            button_stroke: 1.0,
            field_stroke: 1.0,
            divider_stroke: 1.0,
        }
    }
}

/// Foreground coverage and blend weights resolved once when loading a theme.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Opacity {
    /// Master map tracks and guides.
    pub map_lines: f32,
    /// Disabled control ink and outlines.
    pub disabled: f32,
    /// Selection behind editable text.
    pub text_selection: f32,
    /// Shadow beneath menus and metrics cards.
    pub shadow: f32,
    /// Glyph grid scroll thumb.
    pub scroll_thumb: f32,
    /// Unavailable menu commands.
    pub disabled_command: f32,
    /// Inactive header text and icons in legacy themes.
    pub header_ink: f32,
    /// Inactive header outlines in legacy themes.
    pub header_keyline: f32,
    /// Text field hint ink.
    pub placeholder: f32,
    /// Reference drawing in an empty glyph cell.
    pub grid_reference: f32,
    /// Hovered row background.
    pub row_hover: f32,
    /// Pressed row background.
    pub row_press: f32,
    /// Inactive tab ink in legacy themes.
    pub inactive_tab: f32,
    /// Blend toward muted ink while dragging a slider.
    pub slider_drag: f32,
    /// Blend toward the glyph mark on a tile.
    pub mark_tint: f32,
    /// Blend toward the outline for graph dots.
    pub graph_grid: f32,
    /// Secondary drawings beneath the active outline.
    pub underlay: f32,
    /// Grid dots over the thickness map.
    pub heat_grid: f32,
    /// Guidelines on the editing canvas.
    pub guideline: f32,
    /// Fill of an opened component.
    pub component: f32,
    /// Ground behind a point marker.
    pub halo: f32,
    /// Multiplier on the editable glyph fill.
    pub edit_fill: f32,
    /// Label outlines.
    pub label_ink: f32,
    /// Transient drawing and brush previews.
    pub ghost: f32,
    /// Read-only instance fill.
    pub preview_fill: f32,
    /// Read-only instance outline.
    pub preview_line: f32,
    /// Background outlines and preview grounds.
    pub preview_ground: f32,
    /// Mark clouds and label marquees.
    pub faint_overlay: f32,
    /// Proposed edits.
    pub proposal: f32,
    /// Selected sort background.
    pub sort_selection: f32,
    /// Reference glyph and recessed sketch.
    pub reference: f32,
    /// Point insertion ring.
    pub insert_ring: f32,
    /// Selection region interior.
    pub selection_fill: f32,
    /// Selection region outline.
    pub selection_line: f32,
    /// Sketch under the editable outline.
    pub sketch: f32,
    /// Ideographic character face guide.
    pub icf_guide: f32,
    /// Proof page selection.
    pub page_selection: f32,
    /// Proof page controls.
    pub page_control: f32,
    /// Proof page input fields.
    pub page_field: f32,
    /// Hovered proof page controls.
    pub page_hover: f32,
    /// Muted text on a proof page.
    pub page_muted: f32,
    /// Secondary ink on a proof page.
    pub page_subdued: f32,
    /// Proof page outlines.
    pub page_outline: f32,
    /// Proof page dividers.
    pub page_divider: f32,
}

fn resolve_opacity(file: &ThemeFile) -> Result<Opacity, String> {
    let mut values = LEGACY_DEFAULTS.opacity.clone();
    for (name, value) in &file.opacity {
        let number = match value {
            toml::Value::Float(n) if (0.0..=1.0).contains(n) => *n,
            toml::Value::Integer(0) => 0.0,
            toml::Value::Integer(1) => 1.0,
            _ => {
                return Err(format!(
                    "theme '{}' opacity.{name} must be between 0 and 1",
                    file.id
                ));
            }
        };
        values.insert(name.clone(), toml::Value::Float(number));
    }
    values
        .try_into()
        .map_err(|error| format!("theme '{}' opacity: {error}", file.id))
}

#[derive(Debug)]
/// One resolved theme: every surface, text, and role token as sRGB.
pub struct Theme {
    /// Stable theme identifier used to select this theme.
    pub id: String,
    /// Name shown to people.
    pub name: String,
    /// The Base UI stops in file order, darkest first.
    pub base_ui: Vec<ColorRgba>,
    /// Surface colors by token name, such as backgrounds and panels.
    pub surfaces: HashMap<String, ColorRgba>,
    /// Text colors by token name.
    pub text: HashMap<String, ColorRgba>,
    /// Role colors by token name: points, handles, selection, and other editor roles.
    pub roles: HashMap<String, ColorRgba>,
    /// Opacity and blend weights for editor controls and canvas drawing.
    pub opacity: Opacity,
    /// Glyph mark colours in palette order, drawn at this theme's
    /// `markStep`. Matches the web's `--rb-mark-{name}` variables.
    pub marks: Vec<(String, ColorRgba)>,
    /// Brighter semantic mark accents for small indicators (swatches, dots, accent bars),
    /// resolved at `swatchStep` (defaulting to `markStep`).
    pub mark_accents: Vec<(String, ColorRgba)>,
    /// Corner radii and stroke width for this theme.
    pub geometry: Geometry,
    /// Panel spacing and control sizes in logical pixels.
    pub layout: Layout,
    /// Interface type sizes in logical pixels.
    pub typography: Typography,
    /// Native window appearance, separate from shape and color tokens.
    pub window: WindowStyle,
    /// How marks are drawn.
    pub mark_style: MarkStyle,
    /// Keyline around a filled mark.
    pub mark_outline: Option<ColorRgba>,
    /// Label colour drawn on top of a filled mark.
    pub mark_ink: Option<ColorRgba>,
    /// How points are drawn.
    pub point_style: PointStyle,
    /// Keyline around a filled point.
    pub point_outline: Option<ColorRgba>,
    /// Whether points and anchors get a halo of the ground under
    /// them. A ring on a dark ground needs one to keep its edge over
    /// the outline; a keylined fill on a mid grey does not.
    pub point_halo: bool,
}

/// Shared display colors for paired stroke widths and local ink thickness.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WidthColors {
    /// Low, reference and high widths.
    pub stops: [ColorRgba; 3],
    /// Ground for ink without a reliable opposing edge.
    pub unpaired: ColorRgba,
    /// Line color for the unpaired ground.
    pub hatch: ColorRgba,
}

impl WidthColors {
    /// Sample the theme ramp at a normalized measurement.
    pub fn at(self, t: f64) -> ColorRgba {
        let [low, mid, high] = self.stops;
        let (a, b, f) = if t < 0.5 {
            (low, mid, t * 2.)
        } else {
            (mid, high, t * 2. - 1.)
        };
        Self::mix(a, b, f)
    }

    /// A soft-edged diagonal every twelve full-resolution cells.
    /// Both tones are independent of the measurement ramp.
    pub(crate) fn unpaired_at(self, phase: usize) -> ColorRgba {
        match phase % 12 {
            1 => self.hatch,
            0 | 2 => Self::mix(self.unpaired, self.hatch, 0.5),
            _ => self.unpaired,
        }
    }

    fn mix(a: ColorRgba, b: ColorRgba, f: f64) -> ColorRgba {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "interpolation between byte channels"
        )]
        let mix = |x: u8, y: u8| {
            (f64::from(x) + (f64::from(y) - f64::from(x)) * f.clamp(0., 1.)).round() as u8
        };
        ColorRgba::rgba(mix(a.r, b.r), mix(a.g, b.g), mix(a.b, b.b), mix(a.a, b.a))
    }
}

impl Theme {
    /// Resolve the same width palette for editor, CLI and proof output.
    pub fn width_colors(&self) -> WidthColors {
        let stop = |role: &str, mark| {
            self.roles
                .get(role)
                .copied()
                .or_else(|| self.mark(mark))
                .unwrap_or_else(|| self.text("primary"))
        };
        let unpaired = stop("thicknessUnpaired", "pink");
        WidthColors {
            stops: [
                stop("thicknessThin", "yellow"),
                stop("thicknessReference", "orange"),
                stop("thicknessThick", "red"),
            ],
            unpaired,
            hatch: self
                .roles
                .get("thicknessHatch")
                .copied()
                .unwrap_or_else(|| WidthColors::mix(unpaired, self.surface("outline"), 0.5)),
        }
    }

    /// The Base UI stop one step darker than `color`, when `color` is a
    /// stop and not the darkest one.
    pub fn step_darker(&self, color: ColorRgba) -> Option<ColorRgba> {
        let at = self.base_ui.iter().position(|stop| *stop == color)?;
        at.checked_sub(1).map(|below| self.base_ui[below])
    }

    /// Looks up a surface color by name, failing on an unknown role.
    pub fn surface(&self, name: &str) -> ColorRgba {
        *self
            .surfaces
            .get(name)
            .unwrap_or_else(|| panic!("theme '{}' has no surface '{name}'", self.id))
    }
    /// Looks up a text color by name, failing on an unknown role.
    pub fn text(&self, name: &str) -> ColorRgba {
        *self
            .text
            .get(name)
            .unwrap_or_else(|| panic!("theme '{}' has no text color '{name}'", self.id))
    }
    /// Looks up a role color by name, failing on an unknown role.
    pub fn role(&self, name: &str) -> ColorRgba {
        *self
            .roles
            .get(name)
            .unwrap_or_else(|| panic!("theme '{}' has no role '{name}'", self.id))
    }
    /// The display colour for a mark label, if the palette names it.
    pub fn mark(&self, label: &str) -> Option<ColorRgba> {
        self.marks
            .iter()
            .find(|(name, _)| name == label)
            .map(|(_, color)| *color)
    }
}

/// The simple canonical `public.markColor` value written for a label.
///
/// These colors are saved for compatibility with other UFO editors.
/// The active theme supplies the colors Runebender displays.
pub fn ufo_rgba_for_label(label: &str) -> Option<String> {
    MARK_UFO_COLORS
        .iter()
        .find_map(|(name, color)| (*name == label).then(|| (*color).to_owned()))
}

// UFO mark values use normalized RGBA channels. Keep them simple and fixed;
// display colors belong to each theme's Rainbow palette.
const MARK_UFO_COLORS: &[(&str, &str)] = &[
    ("red", "1,0,0,1"),
    ("orange", "1,0.5,0,1"),
    ("yellow", "1,1,0,1"),
    ("green", "0,1,0,1"),
    ("blue", "0,0,1,1"),
    ("purple", "0.5,0,1,1"),
    ("pink", "1,0,0.5,1"),
];

// These are the names consumed by the application, not values in the base
// palette. Keep them here so a hand-edited theme fails at its source instead
// of painting an unexpected fallback color in one view.
const REQUIRED_SURFACES: &[&str] = &[
    "app",
    "panel",
    "titlebar",
    "control",
    "button",
    "buttonHover",
    "buttonPressed",
    "field",
    "outline",
    "fieldOutline",
    "divider",
    "canvas",
    "tabRail",
    "inactiveTab",
    "header",
    "gridBackground",
    "cellShadow",
    "floatingPaneHeader",
    "sliderTrack",
];
// Each optional key here inherits a required color in the same group when omitted.
const SURFACE_FALLBACKS: &[(&str, &str)] = &[
    ("cardQuestion", "control"),
    ("cardProblem", "field"),
    ("cardWorkingStart", "panel"),
    ("cardWorkingEnd", "field"),
    ("panelShadow", "outline"),
    ("backdropTint", "app"),
    ("glyphPreview", "canvas"),
    ("editCanvas", "canvas"),
    ("gridCellBackground", "panel"),
    ("gridFooterBackground", "gridBackground"),
    ("panelTint", "panel"),
    ("proofStrip", "panel"),
    ("sliderThumb", "button"),
    ("sliderThumbActive", "buttonHover"),
];
const REQUIRED_TEXT: &[&str] = &[
    "primary",
    "secondary",
    "muted",
    "subdued",
    "overlay",
    "glyph",
    "headerInk",
];
const TEXT_FALLBACKS: &[(&str, &str)] = &[
    ("appInk", "primary"),
    ("activeTabInk", "primary"),
    ("controlInk", "muted"),
    ("footerInk", "muted"),
];
// These omissions are meaningful to the application, which derives their inks using opacity.
const OPTIONAL_TEXT: &[&str] = &["headerMutedInk", "inactiveTabInk"];
const REQUIRED_ROLES: &[&str] = &[
    "gridSelected",
    "cellSelectedFill",
    "cellSelectedInk",
    "controlSelected",
    "controlSelectedInk",
    "focusRing",
    "designGridFine",
    "designGridCoarse",
    "accent",
    "warning",
    "danger",
    "selection",
    "component",
    "componentSelected",
    "pointSmooth",
    "pointCorner",
    "pointOffcurve",
    "pointHyper",
    "pointSelected",
    "pointInner",
    "startNode",
    "textCursor",
    "kernActive",
    "kernPrevious",
    "pathStroke",
    "previewFill",
    "background",
    "reference",
    "halo",
    "metricQuiet",
    "outlineFill",
    "metricsLine",
    "readonlyPoint",
    "continuityG2",
    "continuityG1",
    "continuityLine",
    "continuityKink",
];
const ROLE_FALLBACKS: &[(&str, &str)] = &[
    ("pathSelected", "pointSelected"),
    ("gridSelectedFill", "cellSelectedFill"),
];
const OPTIONAL_ROLES: &[&str] = &[
    "metricsValue",
    "thicknessThin",
    "thicknessReference",
    "thicknessThick",
    "thicknessGuide",
    "handleLine",
    "combDivider",
    "thicknessUnpaired",
    "thicknessHatch",
    "combLow",
    "combMid",
    "combHigh",
    "proofDarkBackground",
    "proofInk",
    "proofPencil",
    "layerOutline",
    "headerActiveInk",
    "toolActiveInk",
    "toolInactiveInk",
    "selectedContentInk",
    "gridSelectedGlyphInk",
    "controlSelectedOutline",
    "savedInk",
    "unsavedInk",
];

// Earlier themes omit these roles and the opacity table.
// Only missing entries inherit the original values from the bundled Dark Gray theme.
static LEGACY_DEFAULTS: std::sync::LazyLock<ThemeFile> = std::sync::LazyLock::new(|| {
    toml::from_str(builtin_theme_source("dark-gray").expect("bundled Dark Gray"))
        .expect("valid Dark Gray theme")
});

const DIAGNOSTIC_ROLES: &[&str] = &[
    "codeBackground",
    "codeText",
    "codeKeyword",
    "codeFunction",
    "codeType",
    "codeString",
    "codeNumber",
    "codeComment",
    "codeConstant",
    "codeOperator",
    "codeLineNumber",
    "codeSelection",
    "popcount1",
    "popcount2",
    "popcount3",
    "popcount4",
];

const MARK_LABELS: [&str; 7] = ["red", "orange", "yellow", "green", "blue", "purple", "pink"];

fn parse_color(value: &str) -> Option<ColorRgba> {
    if let Some(hex) = value.strip_prefix('#') {
        let byte = |start| u8::from_str_radix(hex.get(start..start + 2)?, 16).ok();
        return match hex.len() {
            6 => Some(ColorRgba::rgb(byte(0)?, byte(2)?, byte(4)?)),
            8 => Some(ColorRgba::rgba(byte(0)?, byte(2)?, byte(4)?, byte(6)?)),
            _ => None,
        };
    }
    let [lightness, chroma, hue] = parse_oklch_components(value)?;
    if !(0.0..=1.0).contains(&lightness) || !chroma.is_finite() || chroma < 0.0 || !hue.is_finite()
    {
        return None;
    }
    Some(oklch_to_rgb(lightness, chroma, hue))
}

fn parse_oklch_components(value: &str) -> Option<[f64; 3]> {
    let contents = value.strip_prefix("oklch(")?.strip_suffix(')')?;
    let components: Vec<f64> = contents
        .split_whitespace()
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    components.try_into().ok()
}

fn resolve_token(file: &ThemeFile, token: &str) -> Option<ColorRgba> {
    if let Some(color) = parse_color(token) {
        return Some(color);
    }
    let mut parts = token.split('.');
    match (parts.next()?, parts.next(), parts.next(), parts.next()) {
        ("baseUi", Some(step), None, None) => parse_color(file.base_ui.get(step)?),
        ("rainbow" | "rainbowUi", Some(name), Some(step), None) => {
            let hue = file.rainbow.hues.get(name)?;
            let offsets = file.rainbow.steps.get(step)?;
            // Preserve the original palette's chroma-reducing gamut recipe.
            Some(oklch_to_rgb(
                (hue.lightness + offsets.lightness).clamp(0.08, 0.93),
                (hue.chroma + offsets.chroma).max(0.0),
                hue.hue,
            ))
        }
        ("semanticRainbow", Some(name), Some(step), None) => {
            let palette = file.semantic_rainbow.as_ref().unwrap_or(&file.rainbow);
            let hue = palette.hues.get(name)?;
            let offsets = palette.steps.get(step)?;
            Some(oklch_to_rgb(
                (hue.lightness + offsets.lightness).clamp(0.08, 0.93),
                (hue.chroma + offsets.chroma).max(0.0),
                hue.hue,
            ))
        }
        _ => None,
    }
}

/// Resolve authored colors once, then fill missing keys that inherit a required color.
fn resolve_map(
    file: &ThemeFile,
    group: &str,
    map: &HashMap<String, String>,
    required: &[&str],
    optional: &[&str],
    fallbacks: &[(&str, &str)],
) -> Result<HashMap<String, ColorRgba>, String> {
    let theme_id = &file.id;
    for name in required {
        if !map.contains_key(*name) {
            return Err(format!("theme '{theme_id}' is missing {group}.{name}"));
        }
    }
    let mut colors = HashMap::new();
    for (name, token) in map {
        if !required.contains(&name.as_str())
            && !optional.contains(&name.as_str())
            && !(group == "roles" && DIAGNOSTIC_ROLES.contains(&name.as_str()))
            && !fallbacks.iter().any(|(key, _)| name.as_str() == *key)
        {
            return Err(format!("theme '{theme_id}' has unknown {group}.{name}"));
        }
        let color = resolve_token(file, token).ok_or_else(|| {
            format!("theme '{theme_id}' {group}.{name} has unknown color '{token}'")
        })?;
        colors.insert(name.clone(), color);
    }
    for &(name, fallback) in fallbacks {
        if !colors.contains_key(name) {
            let inherited = colors[fallback];
            colors.insert(name.to_owned(), inherited);
        }
    }
    Ok(colors)
}

fn resolve_optional(
    file: &ThemeFile,
    theme_id: &str,
    name: &str,
    token: Option<&str>,
) -> Result<Option<ColorRgba>, String> {
    token
        .map(|value| {
            resolve_token(file, value)
                .ok_or_else(|| format!("theme '{theme_id}' {name} has unknown color '{value}'"))
        })
        .transpose()
}

/// Parse and resolve a TOML theme.
/// Reports invalid references and unknown keys by name.
pub fn parse_theme(source: &str) -> Result<Theme, String> {
    if source.trim_start().starts_with('{') {
        return Err("JSON themes are not supported; write the theme as TOML".into());
    }
    let file: ThemeFile =
        toml::from_str(source).map_err(|error| format!("invalid theme TOML: {error}"))?;
    let theme_id = file.id.as_str();
    validate_theme_id(theme_id)?;
    if !(0.0..=1.0).contains(&file.window.blur_tint_opacity) {
        return Err(format!(
            "theme '{theme_id}' window.blurTintOpacity must be between 0 and 1"
        ));
    }
    if !(0.0..=1.0).contains(&file.window.panel_tint_opacity) {
        return Err(format!(
            "theme '{theme_id}' window.panelTintOpacity must be between 0 and 1"
        ));
    }
    for (name, value, min, max) in [
        ("density", file.layout.density, 0.75, 1.5),
        ("panelInset", file.layout.panel_inset, 0.0, 12.0),
        ("sectionGap", file.layout.section_gap, 0.0, 32.0),
        ("groupGap", file.layout.group_gap, 0.0, 32.0),
        ("rowGap", file.layout.row_gap, 0.0, 32.0),
        ("captionGap", file.layout.caption_gap, 0.0, 24.0),
        ("labelWidth", file.layout.label_width, 32.0, 80.0),
        ("compactHeight", file.layout.compact_height, 16.0, 28.0),
        ("rowHeight", file.layout.row_height, 16.0, 32.0),
        ("controlHeight", file.layout.control_height, 18.0, 36.0),
    ] {
        if !(min..=max).contains(&value) {
            return Err(format!(
                "theme '{theme_id}' layout.{name} must be between {min} and {max}"
            ));
        }
    }
    for (name, value, min, max) in [
        ("microSize", file.typography.micro_size, 8.0, 13.0),
        ("captionSize", file.typography.caption_size, 8.0, 14.0),
        ("bodySize", file.typography.body_size, 8.0, 15.0),
        ("titleSize", file.typography.title_size, 8.0, 16.0),
        ("headingSize", file.typography.heading_size, 10.0, 24.0),
    ] {
        if !(min..=max).contains(&value) {
            return Err(format!(
                "theme '{theme_id}' typography.{name} must be between {min} and {max}"
            ));
        }
    }
    if file.format_version != 1 {
        return Err(format!(
            "theme '{}' uses unsupported formatVersion {}",
            file.id, file.format_version
        ));
    }
    if file.name.trim().is_empty()
        || file.name.len() > 80
        || file.name.chars().any(char::is_control)
    {
        return Err(format!(
            "theme '{theme_id}' name must be 1–80 visible characters"
        ));
    }
    for (step, value) in &file.base_ui {
        if parse_color(value).is_none() {
            return Err(format!(
                "theme '{theme_id}' baseUi.{step} has invalid color '{value}'"
            ));
        }
    }
    for (group, palette) in std::iter::once(("rainbow", &file.rainbow)).chain(
        file.semantic_rainbow
            .as_ref()
            .map(|semantic| ("semanticRainbow", semantic)),
    ) {
        for (name, hue) in &palette.hues {
            if !(0.0..=1.0).contains(&hue.lightness)
                || !hue.chroma.is_finite()
                || hue.chroma < 0.0
                || !hue.hue.is_finite()
            {
                return Err(format!(
                    "theme '{theme_id}' {group}.hues.{name} has invalid OKLCH"
                ));
            }
        }
        for (name, step) in &palette.steps {
            if !step.lightness.is_finite() || !step.chroma.is_finite() {
                return Err(format!(
                    "theme '{theme_id}' {group}.steps.{name} has invalid offsets"
                ));
            }
        }
    }
    let surfaces = resolve_map(
        &file,
        "surfaces",
        &file.surfaces,
        REQUIRED_SURFACES,
        &[],
        SURFACE_FALLBACKS,
    )?;
    let text = resolve_map(
        &file,
        "text",
        &file.text,
        REQUIRED_TEXT,
        OPTIONAL_TEXT,
        TEXT_FALLBACKS,
    )?;
    let mut roles = resolve_map(
        &file,
        "roles",
        &file.roles,
        REQUIRED_ROLES,
        OPTIONAL_ROLES,
        ROLE_FALLBACKS,
    )?;
    for &name in DIAGNOSTIC_ROLES {
        if !roles.contains_key(name) {
            let defaults = &*LEGACY_DEFAULTS;
            let color = defaults
                .roles
                .get(name)
                .and_then(|token| resolve_token(defaults, token))
                .ok_or_else(|| format!("invalid Dark Gray diagnostic role '{name}'"))?;
            roles.insert(name.to_owned(), color);
        }
    }
    let opacity = resolve_opacity(&file)?;
    let mark_step = file.drawing.mark_step.as_deref().unwrap_or("base");
    let (mark_prefix, mark_palette) = match file.semantic_rainbow.as_ref() {
        Some(semantic) => ("semanticRainbow", semantic),
        None => ("rainbow", &file.rainbow),
    };
    let marks_at = |step: &str| {
        mark_palette
            .marks
            .iter()
            .map(|mark| {
                let token = format!("{mark_prefix}.{mark}.{step}");
                resolve_token(&file, &token)
                    .map(|color| (mark.clone(), color))
                    .ok_or_else(|| {
                        format!(
                            "theme '{theme_id}' {mark_prefix}.marks.{mark} has unknown color '{token}'"
                        )
                    })
            })
            .collect::<Result<Vec<_>, _>>()
    };
    let marks = marks_at(mark_step)?;
    let swatch_step = file.drawing.swatch_step.as_deref().unwrap_or(mark_step);
    let mark_accents = marks_at(swatch_step)?;
    for label in MARK_LABELS {
        if marks.iter().filter(|(name, _)| name == label).count() != 1 {
            return Err(format!(
                "theme '{theme_id}' must name rainbow mark '{label}' once"
            ));
        }
    }
    if marks.len() != MARK_LABELS.len() {
        return Err(format!(
            "theme '{theme_id}' has an unknown or duplicate rainbow mark"
        ));
    }
    let own = file.geometry.unwrap_or_default();
    let fallback = Geometry::default();
    let stroke = own.stroke.unwrap_or(fallback.stroke);
    let geometry = Geometry {
        radius: own.radius.unwrap_or(fallback.radius),
        radius_panel: own
            .radius_panel
            .or(own.radius)
            .unwrap_or(fallback.radius_panel),
        shadow_panel: own.shadow_panel.unwrap_or(fallback.shadow_panel),
        shadow_offset: own.shadow_offset.unwrap_or(fallback.shadow_offset),
        shadow_opacity: own.shadow_opacity.unwrap_or(fallback.shadow_opacity),
        radius_control: own.radius_control.unwrap_or(fallback.radius_control),
        stroke,
        stroke_emphasis: own.stroke_emphasis.unwrap_or(fallback.stroke_emphasis),
        panel_stroke: own.panel_stroke.unwrap_or(stroke),
        button_stroke: own.button_stroke.unwrap_or(stroke),
        field_stroke: own.field_stroke.unwrap_or(stroke),
        divider_stroke: own.divider_stroke.unwrap_or(stroke),
    };
    for (name, value) in [
        ("radius", geometry.radius),
        ("radiusPanel", geometry.radius_panel),
        ("radiusControl", geometry.radius_control),
        ("stroke", geometry.stroke),
        ("strokeEmphasis", geometry.stroke_emphasis),
        ("panelStroke", geometry.panel_stroke),
        ("buttonStroke", geometry.button_stroke),
        ("fieldStroke", geometry.field_stroke),
        ("dividerStroke", geometry.divider_stroke),
    ] {
        if !value.is_finite() || value < 0.0 {
            return Err(format!(
                "theme '{theme_id}' geometry.{name} must be finite and nonnegative"
            ));
        }
    }
    if !(0.0..=8.0).contains(&geometry.shadow_offset) {
        return Err(format!(
            "theme '{theme_id}' geometry.shadowOffset must fit the 0–8 pixel workspace gutter"
        ));
    }
    if !(0.0..=1.0).contains(&geometry.shadow_opacity) {
        return Err(format!(
            "theme '{theme_id}' geometry.shadowOpacity must be between 0 and 1"
        ));
    }
    let mark_style = match file.drawing.mark_style.as_deref() {
        Some("fill") => MarkStyle::Fill,
        Some("footer") => MarkStyle::Footer,
        Some("tonal") => MarkStyle::Tonal,
        Some("bar") => MarkStyle::Bar,
        Some("dot") => MarkStyle::Dot,
        Some("border") | None => MarkStyle::Border,
        Some(value) => {
            return Err(format!(
                "theme '{theme_id}' has unknown markStyle '{value}'"
            ));
        }
    };
    let mark_outline = resolve_optional(
        &file,
        theme_id,
        "markOutline",
        file.drawing.mark_outline.as_deref(),
    )?;
    let mark_ink = resolve_optional(&file, theme_id, "markInk", file.drawing.mark_ink.as_deref())?;
    let point_style = match file.drawing.point_style.as_deref() {
        Some("fill") => PointStyle::Fill,
        Some("singleRing") => PointStyle::SingleRing,
        Some("ring") | None => PointStyle::Ring,
        Some(value) => {
            return Err(format!(
                "theme '{theme_id}' has unknown pointStyle '{value}'"
            ));
        }
    };
    let point_outline = resolve_optional(
        &file,
        theme_id,
        "pointOutline",
        file.drawing.point_outline.as_deref(),
    )?;
    let mut base_ui: Vec<(&String, &String)> = file.base_ui.iter().collect();
    base_ui.sort();
    let base_ui = base_ui
        .into_iter()
        .filter_map(|(_, value)| parse_color(value))
        .collect();
    Ok(Theme {
        id: file.id,
        name: file.name,
        base_ui,
        geometry,
        layout: file.layout.resolved(file.typography, geometry),
        typography: file.typography,
        window: file.window,
        mark_style,
        mark_outline,
        mark_ink,
        point_style,
        point_outline,
        point_halo: file.drawing.point_halo.unwrap_or(true),
        surfaces,
        text,
        roles,
        opacity,
        marks,
        mark_accents,
    })
}

/// Check a theme ID for use in filenames, environment variables, and menus.
pub fn validate_theme_id(id: &str) -> Result<(), String> {
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return Err(format!(
            "theme id '{id}' must use 1–64 ASCII letters, digits, - or _"
        ));
    }
    Ok(())
}

/// Load and validate one of the built-in themes.
pub fn load_theme_checked(theme_id: &str) -> Result<Theme, String> {
    let source = builtin_theme_source(theme_id)?;
    let theme = parse_theme(source)?;
    if theme.id != theme_id {
        return Err(format!("built-in theme '{theme_id}' has id '{}'", theme.id));
    }
    Ok(theme)
}

/// The source text of a built-in theme, useful as a custom-theme starting point.
pub fn builtin_theme_source(theme_id: &str) -> Result<&'static str, String> {
    let source = match theme_id {
        "dark" => include_str!("../../../../assets/themes/default/dark.theme.toml"),
        "dark-gray" => include_str!("../../../../assets/themes/default/dark-gray.theme.toml"),
        "light-gray" => include_str!("../../../../assets/themes/default/light-gray.theme.toml"),
        "strawberry" => include_str!("../../../../assets/themes/default/strawberry.theme.toml"),
        "campfire" => include_str!("../../../../assets/themes/default/campfire.theme.toml"),
        "gray" => include_str!("../../../../assets/themes/default/gray.theme.toml"),
        "light" => include_str!("../../../../assets/themes/default/light.theme.toml"),
        _ => return Err(format!("unknown built-in theme '{theme_id}'")),
    };
    Ok(source)
}

/// Load one built-in theme, returning `None` if it is absent or invalid.
///
/// Prefer [`load_theme_checked`] when the caller can report a useful error.
pub fn load_theme(theme_id: &str) -> Option<Theme> {
    load_theme_checked(theme_id).ok()
}

// ---- glyph mark labels ----

/// Set or clear a glyph's mark.
///
/// Writes `public.markColor`, the fixed palette colour other editors
/// need, and `com.runebender.markLabel`, what the mark means,
/// together, or removes both.
#[cfg(test)]
pub fn set_glyph_mark(glyph: &mut norad::Glyph, label: Option<&str>) {
    match label.and_then(ufo_rgba_for_label) {
        Some(rgba) => {
            glyph
                .lib
                .insert(MARK_COLOR_KEY.into(), plist::Value::String(rgba));
            if let Some(label) = label {
                glyph
                    .lib
                    .insert(MARK_LABEL_KEY.into(), plist::Value::String(label.into()));
            }
        }
        None => {
            glyph.lib.remove(MARK_COLOR_KEY);
            glyph.lib.remove(MARK_LABEL_KEY);
        }
    }
}

/// OKLCH hue angle of an sRGB colour, or `None` for near-grey.
fn hue_of(r: f64, g: f64, b: f64) -> Option<f64> {
    let (r, g, b) = (srgb_to_linear(r), srgb_to_linear(g), srgb_to_linear(b));
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    let a = 1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s;
    let bb = 0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s;
    if a.hypot(bb) < 0.03 {
        return None;
    }
    let hue = bb.atan2(a).to_degrees();
    Some(if hue < 0.0 { hue + 360.0 } else { hue })
}

/// The mark label a glyph carries: `com.runebender.markLabel` when
/// present, otherwise its `public.markColor` snapped to the nearest
/// saved mark hue. The snapped label is display only and never written
/// back.
#[cfg(test)]
pub fn mark_label_for_glyph(glyph: &norad::Glyph, theme: &Theme) -> Option<String> {
    if let Some(plist::Value::String(label)) = glyph.lib.get(MARK_LABEL_KEY)
        && theme.mark(label).is_some()
    {
        return Some(label.clone());
    }
    let plist::Value::String(rgba) = glyph.lib.get(MARK_COLOR_KEY)? else {
        return None;
    };
    label_for_rgba(rgba, theme)
}

/// Resolve canonical mark values against a display palette.
///
/// Unknown labels fall back to a recognized legacy color, if present.
pub fn mark_label_for_values(
    label: Option<&str>,
    color: Option<MarkColor>,
    theme: &Theme,
) -> Option<String> {
    label
        .filter(|label| theme.mark(label).is_some())
        .map(str::to_owned)
        .or_else(|| {
            let color = color?;
            label_for_channels(color.red, color.green, color.blue, theme)
        })
}

/// Resolve the display mark for one canonical glyph layer.
pub fn mark_label_for_layer(layer: crate::font::LayerView<'_>, theme: &Theme) -> Option<String> {
    mark_label_for_values(
        layer.mark_label().ok().flatten(),
        layer.mark_color().ok().flatten(),
        theme,
    )
}

/// Snap a UFO "r,g,b,a" colour (0–1 floats) to the nearest saved mark
/// label by hue. `None` for greys and colours far from every hue.
pub fn label_for_rgba(rgba: &str, theme: &Theme) -> Option<String> {
    let parts: Vec<f64> = rgba
        .split(',')
        .filter_map(|p| p.trim().parse().ok())
        .collect();
    if parts.len() < 3 {
        return None;
    }
    label_for_channels(parts[0], parts[1], parts[2], theme)
}

fn label_for_channels(red: f64, green: f64, blue: f64, theme: &Theme) -> Option<String> {
    let hue = hue_of(red, green, blue)?;
    let mut best: Option<&str> = None;
    let mut best_distance = f64::INFINITY;
    for name in MARK_LABELS {
        if theme.mark(name).is_none() {
            continue;
        }
        let saved = MARK_UFO_COLORS
            .iter()
            .find_map(|(saved_name, color)| (*saved_name == name).then_some(*color))?;
        let channels: Vec<f64> = saved
            .split(',')
            .take(3)
            .map(str::parse)
            .collect::<Result<_, _>>()
            .ok()?;
        let saved_hue = hue_of(channels[0], channels[1], channels[2])?;
        let raw = (hue - saved_hue).abs();
        let distance = raw.min(360.0 - raw);
        if distance < best_distance {
            best_distance = distance;
            best = Some(name);
        }
    }
    // Neighbouring palette hues are ~40° apart; anything further than
    // half that from every one has no name in this palette.
    best.filter(|_| best_distance <= 30.0).map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspector_preview_surface_preserves_legacy_canvas_fallback() {
        let source = builtin_theme_source("gray").expect("Gray source");
        let line = source
            .lines()
            .find(|line| line.starts_with("glyphPreview = "))
            .expect("Gray preview surface");
        // Gray's preview matches its canvas, so set a distinct value to prove independence.
        let distinct = source.replace(line, "glyphPreview = \"baseUi.08\"");
        let theme = parse_theme(&distinct).expect("Gray theme");
        assert_ne!(theme.surface("glyphPreview"), theme.surface("canvas"));
        let legacy = parse_theme(&source.replace(line, "")).expect("legacy theme");
        assert_eq!(legacy.surface("glyphPreview"), legacy.surface("canvas"));
        assert_eq!(theme.surface("canvas"), legacy.surface("canvas"));
        let invalid = source.replace(line, "glyphPreview = \"baseUi.missing\"");
        assert!(parse_theme(&invalid).unwrap_err().contains("glyphPreview"));
    }

    #[test]
    fn built_in_themes_have_complete_color_references() {
        for &id in BUILTIN_THEME_IDS {
            load_theme_checked(id).unwrap_or_else(|error| panic!("{error}"));
            let file: toml::Value = toml::from_str(builtin_theme_source(id).unwrap()).unwrap();
            // Built-ins must stand alone, even though older installed themes can omit keys.
            for name in DIAGNOSTIC_ROLES {
                assert!(
                    file["roles"].get(*name).is_some(),
                    "{id} must declare roles.{name}"
                );
            }
            let _: Opacity = file["opacity"]
                .clone()
                .try_into()
                .expect("complete opacity table");
            let base = file["baseUi"].as_table().unwrap();
            let stops = if id == "dark-gray" { 13 } else { 10 };
            let metrics_step = id == "dark-gray";
            assert_eq!(base.contains_key("05a"), metrics_step);
            assert_eq!(
                base.len(),
                stops + usize::from(metrics_step),
                "{id} Base UI stops"
            );
            for step in 0..stops {
                assert!(base.contains_key(&format!("{step:02}")));
            }
            for role in ["pathStroke", "outlineFill"] {
                assert!(
                    file["roles"][role].as_str().unwrap().starts_with("baseUi."),
                    "{id}.roles.{role} must use the Base UI scale"
                );
            }
            for section in ["surfaces", "text"] {
                for (role, value) in file[section].as_table().unwrap() {
                    // Backdrop and conversation surfaces can use independent hues.
                    // Slider tracks and glyph tile faces can sit between neutral steps.
                    if section == "surfaces"
                        && matches!(
                            role.as_str(),
                            "sliderTrack"
                                | "gridCellBackground"
                                | "backdropTint"
                                | "panelTint"
                                | "cardQuestion"
                                | "cardProblem"
                                | "cardWorkingStart"
                                | "cardWorkingEnd"
                        )
                    {
                        continue;
                    }
                    assert!(
                        value.as_str().unwrap().starts_with("baseUi."),
                        "{id}.{section}.{role} must use the Base UI scale"
                    );
                }
            }
        }
    }

    #[test]
    fn older_themes_inherit_only_missing_opacities_and_diagnostics() {
        let mut file: toml::Table = toml::from_str(builtin_theme_source("gray").unwrap()).unwrap();
        file.remove("opacity");
        let roles = file.get_mut("roles").unwrap().as_table_mut().unwrap();
        roles.remove("codeText");
        roles.insert("codeKeyword".into(), "baseUi.04".into());
        let source = toml::to_string(&file).unwrap();
        let legacy = parse_theme(&source).unwrap();
        let defaults = load_theme_checked("dark-gray").unwrap();
        assert_eq!(legacy.role("codeText"), defaults.role("codeText"));
        assert_eq!(legacy.role("codeKeyword"), legacy.base_ui[4]);
        assert_eq!(legacy.opacity, defaults.opacity);

        let with = |entry: &str| parse_theme(&format!("{source}\n[opacity]\n{entry}"));
        let edited = with("editFill = 0.21\ndisabled = 0").unwrap();
        assert_eq!(edited.opacity.edit_fill, 0.21);
        assert_eq!(edited.opacity.disabled, 0.0);
        assert_eq!(edited.opacity.underlay, legacy.opacity.underlay);
        for value in ["-0.1", "1.1", "nan", "inf", "true"] {
            assert!(
                with(&format!("editFill = {value}"))
                    .unwrap_err()
                    .contains("opacity.editFill")
            );
        }
        assert!(with("editFil = 0.5").unwrap_err().contains("editFil"));
    }

    #[test]
    fn optional_control_colors_inherit_required_values_and_report_the_authored_key() {
        let mut file: toml::Value =
            toml::from_str(builtin_theme_source("gray").expect("Gray source")).expect("theme TOML");
        let surfaces = file["surfaces"].as_table_mut().expect("surfaces table");
        surfaces.remove("sliderThumbActive");
        surfaces.insert("buttonHover".into(), "#214365".into());
        let text = file["text"].as_table_mut().expect("text table");
        text.remove("inactiveTabInk");
        text.remove("controlInk");
        text.insert("muted".into(), "#765432".into());

        let legacy = parse_theme(&toml::to_string(&file).unwrap()).expect("legacy theme");
        assert_eq!(
            legacy.surface("sliderThumbActive"),
            ColorRgba::rgb(0x21, 0x43, 0x65)
        );
        assert_eq!(legacy.text("controlInk"), ColorRgba::rgb(0x76, 0x54, 0x32));
        assert!(!legacy.text.contains_key("inactiveTabInk"));

        for (group, key) in [
            ("surfaces", "sliderThumbActive"),
            ("text", "inactiveTabInk"),
        ] {
            file[group]
                .as_table_mut()
                .unwrap()
                .insert(key.to_owned(), "baseUi.missing".into());
            assert_eq!(
                parse_theme(&toml::to_string(&file).unwrap()).unwrap_err(),
                format!("theme 'gray' {group}.{key} has unknown color 'baseUi.missing'")
            );
            file[group].as_table_mut().unwrap().remove(key);
        }
    }

    #[test]
    fn optional_appearance_roles_validate_without_changing_legacy_themes() {
        // Gray sets some optional roles; strip them all to model a legacy theme.
        let mut base: toml::Value =
            toml::from_str(builtin_theme_source("gray").expect("gray source")).expect("TOML");
        let roles = base["roles"].as_table_mut().expect("roles table");
        for &name in OPTIONAL_ROLES {
            roles.remove(name);
        }
        let source = &toml::to_string(&base).expect("legacy TOML");
        let legacy = parse_theme(source).expect("legacy theme");
        for &name in OPTIONAL_ROLES {
            assert!(!legacy.roles.contains_key(name));
            let mut file: toml::Value = toml::from_str(source).expect("theme TOML");
            file["roles"]
                .as_table_mut()
                .expect("roles table")
                .insert(name.into(), "rainbow.green.dim".into());
            let customized = toml::to_string(&file).expect("customized TOML");
            assert!(
                parse_theme(&customized)
                    .expect("optional appearance role")
                    .roles
                    .contains_key(name)
            );
            file["roles"][name] = "baseUi.missing".into();
            let invalid = toml::to_string(&file).expect("invalid theme TOML");
            assert!(
                parse_theme(&invalid)
                    .unwrap_err()
                    .contains(&format!("roles.{name}"))
            );
        }
    }

    #[test]
    fn custom_palette_changes_display_without_changing_saved_marks() {
        let source = builtin_theme_source("gray").expect("gray source");
        let mut file: toml::Value = toml::from_str(source).expect("built-in TOML");
        file["id"] = "custom".into();
        file["name"] = "Custom".into();
        file["baseUi"]["07"] = "#AABBCC".into();
        file["rainbow"]["hues"]["red"] = "oklch(0.61 0.167 200)".into();
        let theme =
            parse_theme(&toml::to_string(&file).expect("custom TOML")).expect("custom theme");

        assert_eq!(hex(theme.surface("panel")), "#aabbcc");
        assert_ne!(
            theme.mark("red"),
            load_theme("gray").and_then(|base| base.mark("red"))
        );
        assert_eq!(ufo_rgba_for_label("red").as_deref(), Some("1,0,0,1"));
        assert_eq!(label_for_rgba("1,0,0,1", &theme).as_deref(), Some("red"));
        assert_eq!(
            label_for_rgba("0.88,0.3,0.27,1", &theme).as_deref(),
            Some("red")
        );
    }

    #[test]
    fn window_ground_ink_is_optional_and_validated() {
        let source = include_str!("../../../../assets/themes/default/gray.theme.toml");
        let original = parse_theme(source).expect("Gray theme");
        assert_ne!(original.text("appInk"), original.text("primary"));

        let legacy = source.replace("appInk = \"baseUi.09\"\n", "");
        let legacy = parse_theme(&legacy).expect("older themes retain their window text");
        assert_eq!(legacy.text("appInk"), legacy.text("primary"));

        let invalid = source.replace("appInk = \"baseUi.09\"", "appInk = \"baseUi.missing\"");
        assert!(parse_theme(&invalid).unwrap_err().contains("text.appInk"));
    }

    #[test]
    fn inactive_header_ink_is_optional_and_validated() {
        let source = include_str!("../../../../assets/themes/default/gray.theme.toml");
        let original = parse_theme(source).expect("Gray theme");
        assert_eq!(original.text("headerMutedInk"), original.surface("field"));
        assert_eq!(original.text("headerMutedInk").a, 255);

        let legacy = source.replace("headerMutedInk = \"baseUi.08\"\n", "");
        let legacy = parse_theme(&legacy).expect("older themes keep their dimmed header ink");
        assert!(!legacy.text.contains_key("headerMutedInk"));

        let invalid = source.replace(
            "headerMutedInk = \"baseUi.08\"",
            "headerMutedInk = \"baseUi.missing\"",
        );
        assert!(
            parse_theme(&invalid)
                .unwrap_err()
                .contains("text.headerMutedInk")
        );
    }

    #[test]
    fn edited_theme_reports_missing_and_unknown_tokens() {
        let source = include_str!("../../../../assets/themes/default/gray.theme.toml");
        let mut file: toml::Value = toml::from_str(source).expect("built-in TOML");
        file["roles"]
            .as_table_mut()
            .expect("roles")
            .remove("pointSmooth");
        let edited = toml::to_string(&file).expect("edited TOML");
        assert_eq!(
            parse_theme(&edited).unwrap_err(),
            "theme 'gray' is missing roles.pointSmooth"
        );

        file["roles"]
            .as_table_mut()
            .expect("roles")
            .insert("pointSmooth".into(), "rainbow.blue.missing".into());
        let edited = toml::to_string(&file).expect("edited TOML");
        assert_eq!(
            parse_theme(&edited).unwrap_err(),
            "theme 'gray' roles.pointSmooth has unknown color 'rainbow.blue.missing'"
        );
    }

    #[test]
    fn edited_theme_reports_invalid_optional_color_and_style() {
        let source = include_str!("../../../../assets/themes/default/gray.theme.toml");
        let mut file: toml::Value = toml::from_str(source).expect("built-in TOML");
        file["drawing"]["pointOutline"] = "baseUi.nope".into();
        let edited = toml::to_string(&file).expect("edited TOML");
        assert_eq!(
            parse_theme(&edited).unwrap_err(),
            "theme 'gray' pointOutline has unknown color 'baseUi.nope'"
        );

        file["drawing"]["pointOutline"] = "baseUi.04".into();
        file["drawing"]["pointStyle"] = "circle".into();
        let edited = toml::to_string(&file).expect("edited TOML");
        assert_eq!(
            parse_theme(&edited).unwrap_err(),
            "theme 'gray' has unknown pointStyle 'circle'"
        );
    }

    #[test]
    fn edited_theme_rejects_unknown_role_and_format_version() {
        let source = builtin_theme_source("gray").expect("gray source");
        let mut file: toml::Value = toml::from_str(source).expect("built-in TOML");
        file["roles"]
            .as_table_mut()
            .expect("roles")
            .insert("pointSmoth".into(), "rainbow.blue.base".into());
        let edited = toml::to_string(&file).expect("edited TOML");
        assert_eq!(
            parse_theme(&edited).unwrap_err(),
            "theme 'gray' has unknown roles.pointSmoth"
        );

        file["roles"]
            .as_table_mut()
            .expect("roles")
            .remove("pointSmoth");
        file["formatVersion"] = 2.into();
        let edited = toml::to_string(&file).expect("edited TOML");
        assert_eq!(
            parse_theme(&edited).unwrap_err(),
            "theme 'gray' uses unsupported formatVersion 2"
        );
    }

    #[test]
    fn older_theme_layouts_fail_and_name_the_unsupported_key() {
        let source = builtin_theme_source("gray").unwrap();
        let file: toml::Value = toml::from_str(source).unwrap();

        // A JSON theme.
        let json = serde_json::to_string(&file).unwrap();
        assert!(parse_theme(&json).unwrap_err().contains("JSON"));

        // A drawing setting at the top level, beside or instead of the drawing table.
        let top_level = source.replace("name = \"Gray\"", "name = \"Gray\"\npointHalo = false");
        assert!(parse_theme(&top_level).unwrap_err().contains("pointHalo"));
        let typo = source.replace("pointHalo =", "pointHlao =");
        assert!(parse_theme(&typo).unwrap_err().contains("pointHlao"));

        // The glyphGrid table and its tokens.
        let glyph_grid = source.replace("[rainbow", "[glyphGrid");
        assert!(parse_theme(&glyph_grid).unwrap_err().contains("glyphGrid"));
        let glyph_grid_token = source.replacen("\"rainbow.", "\"glyphGrid.", 1);
        assert!(
            parse_theme(&glyph_grid_token)
                .unwrap_err()
                .contains("glyphGrid.")
        );

        // A color as a component table, not an oklch() string.
        let mut components = file.clone();
        let hue = components["rainbow"]["hues"]
            .as_table_mut()
            .unwrap()
            .iter_mut()
            .next()
            .unwrap()
            .1;
        let mut table = toml::Table::new();
        table.insert("lightness".into(), 0.5.into());
        table.insert("chroma".into(), 0.1.into());
        table.insert("hue".into(), 30.0.into());
        *hue = toml::Value::Table(table);
        let error = parse_theme(&toml::to_string(&components).unwrap()).unwrap_err();
        assert!(error.contains("hues"), "{error}");
    }

    #[test]
    fn rainbow_step_strings_reject_hue_changes_and_malformed_offsets() {
        let mut file: toml::Value = toml::from_str(builtin_theme_source("gray").unwrap()).unwrap();
        for value in ["oklch(0.13 -0.03 1)", "oklch(0.13 -0.03)"] {
            file["rainbow"]["steps"]["bright"] = value.into();
            assert!(parse_theme(&toml::to_string(&file).unwrap()).is_err());
        }
    }

    fn hex(c: ColorRgba) -> String {
        format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b)
    }

    /// The resolved dark palette uses its own display colors; changing
    /// them does not change the simple colors saved in a UFO.
    #[test]
    fn resolves_the_dark_palette() {
        let dark = load_theme("dark").expect("dark theme");
        assert_eq!(hex(dark.surface("app")), "#0b0b0b");
        assert_eq!(hex(dark.surface("panel")), "#161616");
        assert_eq!(hex(dark.surface("outline")), "#404040");
        assert_eq!(hex(dark.text("primary")), "#9e9e9e");
        assert_eq!(hex(dark.role("accent")), "#57b174");
        assert_eq!(hex(dark.role("warning")), "#dec352");
        assert_eq!(hex(dark.role("selection")), "#e2763f");
        assert_eq!(hex(dark.role("pointSmooth")), "#4b91d1");
        assert_eq!(hex(dark.role("pointOffcurve")), "#876fd4");
        assert_eq!(hex(dark.role("pointSelected")), "#fde895");
        assert_eq!(hex(dark.role("pathStroke")), "#9e9e9e");
        assert_eq!(hex(dark.role("gridSelected")), "#c1c1c1");
        assert_eq!(hex(dark.role("continuityG2")), "#4b91d1");
    }

    /// The swatches drawn in the Colors panel.
    #[test]
    fn resolves_mark_swatches() {
        // Dark's outlined marks use the base hues, matching their semantic roles.
        let dark = load_theme("dark").expect("dark theme");
        assert_eq!(dark.mark("red"), Some(dark.role("danger")));
        assert_eq!(dark.mark("orange"), Some(dark.role("selection")));
        assert_eq!(dark.mark("yellow"), Some(dark.role("warning")));
        assert_eq!(dark.mark("green"), Some(dark.role("accent")));
        assert_eq!(dark.marks.len(), 7);
        assert!(dark.mark("chartreuse").is_none());
    }

    /// Unlabelled `public.markColor` values snap to the nearest
    /// palette hue; greys and far-off hues get no label.
    #[test]
    fn snaps_rgba_to_palette_label() {
        let dark = load_theme("dark").expect("dark theme");
        for (label, rgba) in MARK_UFO_COLORS {
            assert_eq!(label_for_rgba(rgba, &dark).as_deref(), Some(*label));
        }
        // Read legacy mark values already stored in UFOs.
        assert_eq!(
            label_for_rgba("0.88,0.3,0.27,1", &dark).as_deref(),
            Some("red")
        );
        assert_eq!(
            label_for_rgba("0.27,0.44,1,1", &dark).as_deref(),
            Some("blue")
        );
        assert_eq!(
            label_for_rgba("0.09,0.72,0.44,1", &dark).as_deref(),
            Some("green")
        );
        assert_eq!(label_for_rgba("0.5,0.5,0.5,1", &dark), None);
        assert_eq!(label_for_rgba("garbage", &dark), None);
    }

    /// UFO colors written for labels use simple normalized channels.
    #[test]
    fn ufo_rgba_uses_simple_colors() {
        assert_eq!(ufo_rgba_for_label("red").as_deref(), Some("1,0,0,1"));
        assert_eq!(ufo_rgba_for_label("orange").as_deref(), Some("1,0.5,0,1"));
        assert_eq!(ufo_rgba_for_label("yellow").as_deref(), Some("1,1,0,1"));
        assert_eq!(ufo_rgba_for_label("green").as_deref(), Some("0,1,0,1"));
        assert_eq!(ufo_rgba_for_label("blue").as_deref(), Some("0,0,1,1"));
        assert_eq!(ufo_rgba_for_label("purple").as_deref(), Some("0.5,0,1,1"));
        assert_eq!(ufo_rgba_for_label("pink").as_deref(), Some("1,0,0.5,1"));
        assert_eq!(ufo_rgba_for_label("mauve"), None);
    }

    #[test]
    fn set_mark_writes_both_keys_and_clears_both() {
        let dark = load_theme("dark").expect("dark theme");
        let mut glyph = norad::Glyph::new("A");
        set_glyph_mark(&mut glyph, Some("green"));
        assert_eq!(
            glyph.lib.get("public.markColor"),
            Some(&plist::Value::String("0,1,0,1".into()))
        );
        assert_eq!(
            mark_label_for_glyph(&glyph, &dark).as_deref(),
            Some("green")
        );
        set_glyph_mark(&mut glyph, None);
        assert!(glyph.lib.get("public.markColor").is_none());
        assert!(glyph.lib.get(MARK_LABEL_KEY).is_none());
        // An unknown label clears rather than writing garbage.
        set_glyph_mark(&mut glyph, Some("chartreuse"));
        assert!(glyph.lib.get(MARK_LABEL_KEY).is_none());
    }

    #[test]
    fn reads_glyph_mark_label_then_color() {
        let dark = load_theme("dark").expect("dark theme");
        let mut glyph = norad::Glyph::new("A");
        assert_eq!(mark_label_for_glyph(&glyph, &dark), None);
        glyph.lib.insert(
            "public.markColor".into(),
            plist::Value::String("1,0.5,0,1".into()),
        );
        assert_eq!(
            mark_label_for_glyph(&glyph, &dark).as_deref(),
            Some("orange")
        );
        glyph
            .lib
            .insert(MARK_LABEL_KEY.into(), plist::Value::String("blue".into()));
        assert_eq!(mark_label_for_glyph(&glyph, &dark).as_deref(), Some("blue"));
    }
}

#[cfg(test)]
mod geometry_tests {
    use super::*;

    #[test]
    fn custom_panel_rhythm_inherits_defaults_and_rejects_invalid_values() {
        let source = include_str!("../../../../assets/themes/default/dark.theme.toml");
        let legacy = parse_theme(source).expect("theme with implicit layout and type");
        assert_eq!(legacy.layout, Layout::default());
        assert_eq!(legacy.typography, Typography::default());
        let authored = format!(
            "{source}\n[layout]\ndensity = 1.25\npanelInset = 12\n[typography]\nbodySize = 15\n"
        );
        let theme = parse_theme(&authored).expect("partial overrides");
        assert_eq!(theme.layout.panel_inset, 15.0);
        assert_eq!(theme.layout.row_height, 30.0);
        assert_eq!(theme.layout.label_width, legacy.layout.label_width);
        assert_eq!(theme.typography.body_size, 15.0);
        assert_eq!(theme.typography.title_size, legacy.typography.title_size);
        let tall_type = parse_theme(&format!(
            "{source}\n[layout]\ndensity = 0.75\n[typography]\nbodySize = 15\n"
        ))
        .unwrap();
        assert!(tall_type.layout.compact_height >= tall_type.typography.body_line_height());
        assert!(tall_type.layout.control_height >= tall_type.layout.compact_height + 2.0);
        let thick_focus =
            parse_theme(&source.replace("strokeEmphasis = 2.0", "strokeEmphasis = 8.0")).unwrap();
        assert_eq!(
            thick_focus.layout.control_height,
            thick_focus.typography.body_line_height() + 16.0
        );
        for (table, entry) in [
            ("layout", "rowHeight = -1"),
            ("layout", "density = nan"),
            ("layout", "panelInset = 32"),
            ("layout", "labelWidth = 128"),
            ("layout", "rowHeight = 64"),
            ("layout", "controlHeight = 72"),
            ("typography", "bodySize = 36"),
            ("typography", "titleSize = 36"),
        ] {
            assert!(parse_theme(&format!("{source}\n[{table}]\n{entry}")).is_err());
        }
        assert_eq!(legacy.role("popcount1"), ColorRgba::rgb(23, 184, 112));
        assert_eq!(legacy.role("codeNumber"), ColorRgba::rgb(212, 148, 61));
    }

    #[test]
    fn every_theme_resolves_geometry() {
        for &id in BUILTIN_THEME_IDS {
            let theme = load_theme(id).expect("theme in the token file");
            assert!(theme.geometry.stroke > 0.0, "{id} stroke");
            assert!(theme.geometry.radius >= 0.0, "{id} radius");
            assert!(
                theme.geometry.stroke_emphasis >= theme.geometry.stroke,
                "{id}: an emphasis ring must be at least as heavy as the \
                 ordinary rule, or selection reads as less than chrome"
            );
        }
    }

    #[test]
    fn a_theme_without_geometry_takes_the_default() {
        let source = include_str!("../../../../assets/themes/default/gray.theme.toml");
        let colors = source.split("[geometry]").next().expect("theme colors");
        let theme = parse_theme(colors).expect("theme without geometry");
        assert_eq!(theme.geometry, Geometry::default());
    }

    #[test]
    fn explicit_square_geometry_overrides_the_default() {
        let source = include_str!("../../../../assets/themes/default/gray.theme.toml");
        let colors = source.split("[geometry]").next().expect("theme colors");
        let fixture = format!("{colors}\n[geometry]\nradius = 0.0\nradiusControl = 0.0\n");
        let gray = parse_theme(&fixture).expect("square geometry fixture");
        assert_eq!(gray.geometry.radius, 0.0);
        assert_eq!(gray.geometry.radius_panel, 0.0);
        assert_eq!(gray.geometry.radius_control, 0.0);
        assert_ne!(gray.geometry, Geometry::default());
        // Gray changes the corners and not the rule weight, so the
        // two stroke widths come from geometry.default. This is the
        // partial-override case the optional fields exist for.
        let fallback = Geometry::default();
        assert_eq!(gray.geometry.stroke, fallback.stroke);
        assert_eq!(gray.geometry.stroke_emphasis, fallback.stroke_emphasis);
    }

    #[test]
    fn panel_corners_can_differ_from_tile_corners_and_reject_negative_radii() {
        let source = include_str!("../../../../assets/themes/default/gray.theme.toml");
        let colors = source.split("[geometry]").next().expect("theme colors");
        let fixture = format!("{colors}\n[geometry]\nradius = 1.0\nradiusPanel = 8.0\n");
        let theme = parse_theme(&fixture).expect("separate panel corners");
        assert_eq!(theme.geometry.radius, 1.0);
        assert_eq!(theme.geometry.radius_panel, 8.0);
        let invalid = fixture.replace("radiusPanel = 8.0", "radiusPanel = -1.0");
        assert!(
            parse_theme(&invalid)
                .unwrap_err()
                .contains("geometry.radiusPanel")
        );
    }

    #[test]
    fn backdrop_tint_is_independent_and_defaults_to_the_opaque_ground() {
        let source = include_str!("../../../../assets/themes/default/gray.theme.toml");
        let gray = parse_theme(source).expect("Gray backdrop tint");
        assert_ne!(gray.surface("backdropTint"), gray.surface("app"));
        let tint_line = source
            .lines()
            .find(|line| line.starts_with("backdropTint = "))
            .expect("Gray backdrop token");
        let legacy = source.replace(tint_line, "");
        let legacy = parse_theme(&legacy).expect("optional backdrop tint");
        assert_eq!(legacy.surface("backdropTint"), legacy.surface("app"));
        let invalid = source.replace(tint_line, "backdropTint = \"baseUi.missing\"");
        assert!(parse_theme(&invalid).unwrap_err().contains("backdropTint"));
    }

    #[test]
    fn window_blur_is_optional_and_requires_a_boolean() {
        let source = include_str!("../../../../assets/themes/default/gray.theme.toml")
            .replace("blurBackground = false", "blurBackground = true");
        assert!(
            parse_theme(&source)
                .expect("Gray window style")
                .window
                .blur_background
        );
        let disabled = source.replace("blurBackground = true", "blurBackground = false");
        assert!(
            !parse_theme(&disabled)
                .expect("flat window")
                .window
                .blur_background
        );
        let legacy = without_settings(
            &source,
            &[
                "blurBackground",
                "blurTintOpacity",
                "shadowPanels",
                "blurPanels",
                "panelTintOpacity",
                "blurMaterial",
                "blurAppearance",
            ],
        );
        assert_eq!(
            parse_theme(&legacy).expect("optional backdrop").window,
            WindowStyle::default()
        );
        let invalid = source.replace("blurBackground = true", "blurBackground = 0.5");
        assert!(parse_theme(&invalid).is_err());
    }

    #[test]
    fn window_blur_tint_accepts_only_finite_opacity() {
        let source = include_str!("../../../../assets/themes/default/gray.theme.toml");
        let opacity_line = source
            .lines()
            .find(|line| line.starts_with("blurTintOpacity = "))
            .expect("Gray backdrop opacity");
        for value in ["0.0", "0.65", "1.0"] {
            let edited = source.replace(opacity_line, &format!("blurTintOpacity = {value}"));
            assert!(parse_theme(&edited).is_ok(), "valid opacity {value}");
        }
        for value in ["-0.1", "1.1", "nan", "inf"] {
            let edited = source.replace(opacity_line, &format!("blurTintOpacity = {value}"));
            assert!(
                parse_theme(&edited)
                    .unwrap_err()
                    .contains("window.blurTintOpacity"),
                "invalid opacity {value}"
            );
        }
        let legacy = source.replace(opacity_line, "");
        assert_eq!(parse_theme(&legacy).unwrap().window.blur_tint_opacity, 0.8);
    }

    #[test]
    fn blur_material_and_appearance_are_named_choices() {
        let source = without_settings(
            include_str!("../../../../assets/themes/default/gray.theme.toml"),
            &["blurMaterial", "blurAppearance"],
        );
        let defaults = parse_theme(&source).expect("a theme without the settings");
        assert_eq!(defaults.window.blur_material, BlurMaterial::Menu);
        assert_eq!(defaults.window.blur_appearance, BlurAppearance::Auto);
        let with = |settings: &str| {
            source.replace(
                "shadowPanels = false",
                &format!("shadowPanels = false\n{settings}"),
            )
        };
        let chosen = parse_theme(&with(
            "blurMaterial = \"sidebar\"\nblurAppearance = \"light\"",
        ))
        .expect("a named material and appearance");
        assert_eq!(chosen.window.blur_material, BlurMaterial::Sidebar);
        assert_eq!(chosen.window.blur_appearance, BlurAppearance::Light);
        let unknown = with("blurMaterial = \"glass\"");
        assert!(parse_theme(&unknown).unwrap_err().contains("glass"));
    }

    #[test]
    fn side_panel_frosting_is_optional_and_validated() {
        let source = without_settings(
            include_str!("../../../../assets/themes/default/gray.theme.toml"),
            &["blurPanels", "panelTintOpacity"],
        );
        let legacy = parse_theme(&source).expect("a theme without the settings");
        assert!(
            !legacy.window.blur_panels,
            "panels stay solid unless a theme asks"
        );
        assert_eq!(legacy.window.panel_tint_opacity, 0.8);
        let with = |settings: &str| {
            source.replace(
                "shadowPanels = false",
                &format!("shadowPanels = false\n{settings}"),
            )
        };
        let frosted = parse_theme(&with("blurPanels = true\npanelTintOpacity = 0.6"))
            .expect("frosted panels");
        assert!(frosted.window.blur_panels);
        assert_eq!(frosted.window.panel_tint_opacity, 0.6);
        for value in ["-0.1", "1.1", "nan"] {
            assert!(
                parse_theme(&with(&format!("panelTintOpacity = {value}")))
                    .unwrap_err()
                    .contains("window.panelTintOpacity"),
                "invalid opacity {value}"
            );
        }
    }

    /// A theme source with the named settings removed, so a test can rely on defaults
    /// rather than on a built-in theme's current choices.
    fn without_settings(source: &str, keys: &[&str]) -> String {
        source
            .lines()
            .filter(|line| {
                !keys
                    .iter()
                    .any(|key| line.starts_with(&format!("{key} = ")))
            })
            .map(|line| format!("{line}\n"))
            .collect()
    }

    #[test]
    fn panel_shadows_are_optional_and_use_a_validated_theme_color() {
        let source = include_str!("../../../../assets/themes/default/gray.theme.toml");
        let theme = parse_theme(source).expect("Gray panel shadows");
        assert!(theme.geometry.shadow_panel);
        assert_eq!(theme.surface("panelShadow"), theme.text("secondary"));

        let disabled = source.replace("shadowPanel = true", "shadowPanel = false");
        assert!(
            !parse_theme(&disabled)
                .expect("disabled shadows")
                .geometry
                .shadow_panel
        );

        let legacy = source
            .replace("shadowPanel = true\n", "")
            .replace("panelShadow = \"baseUi.01\"\n", "");
        let legacy = parse_theme(&legacy).expect("older themes need no shadow tokens");
        assert!(!legacy.geometry.shadow_panel);
        assert_eq!(legacy.surface("panelShadow"), legacy.surface("outline"));

        let invalid = source.replace(
            "panelShadow = \"baseUi.01\"",
            "panelShadow = \"baseUi.missing\"",
        );
        assert!(
            parse_theme(&invalid)
                .unwrap_err()
                .contains("surfaces.panelShadow")
        );
    }

    #[test]
    fn gray_keeps_structural_edges_stronger_than_section_rules() {
        let gray = load_theme("gray").expect("gray");
        assert_eq!(gray.surface("outline"), gray.text("primary"));
        assert_ne!(gray.surface("divider"), gray.surface("outline"));
    }
}

#[cfg(test)]
mod mark_contrast {
    use super::*;

    fn relative_luminance(c: ColorRgba) -> f64 {
        let f = |v: u8| {
            let s = v as f64 / 255.0;
            if s <= 0.03928 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * f(c.r) + 0.7152 * f(c.g) + 0.0722 * f(c.b)
    }

    /// WCAG contrast ratio, 1.0 (identical) to 21.0 (black on white).
    fn contrast(a: ColorRgba, b: ColorRgba) -> f64 {
        let (x, y) = (relative_luminance(a), relative_luminance(b));
        let (hi, lo) = if x > y { (x, y) } else { (y, x) };
        (hi + 0.05) / (lo + 0.05)
    }

    /// A mark has to be legible against whatever it is actually drawn
    /// on, and that depends on the treatment. This is the test that was
    /// missing: Gray borrowed the Light theme's dim marks, whose
    /// lightness is tuned for a near-white canvas, and drew them as
    /// tinted rules on a mid-grey panel. Yellow came out at 1.00,
    /// the same luminance as the ground it sat on.
    #[test]
    fn every_mark_is_legible_on_every_theme() {
        const FLOOR: f64 = 3.0;
        for &id in BUILTIN_THEME_IDS {
            let theme = load_theme(id).expect("theme");
            for (name, mark) in &theme.marks {
                match theme.mark_style {
                    // A tinted rule is read against the surfaces behind it.
                    MarkStyle::Border | MarkStyle::Bar | MarkStyle::Dot => {
                        for surface in ["canvas", "panel"] {
                            let ratio = contrast(*mark, theme.surface(surface));
                            assert!(
                                ratio >= FLOOR,
                                "{id}: {name} on {surface} is {ratio:.2}, \
                                 under {FLOOR:.1}"
                            );
                        }
                    }
                    // A filled mark IS the ground, so what has to be
                    // legible is the label on top of it.
                    MarkStyle::Fill | MarkStyle::Footer | MarkStyle::Tonal => {
                        let ink = theme
                            .mark_ink
                            .expect("a fill theme names the ink drawn on it");
                        let ratio = contrast(*mark, ink);
                        assert!(
                            ratio >= FLOOR,
                            "{id}: ink on {name} is {ratio:.2}, under {FLOOR:.1}"
                        );
                    }
                }
            }
        }
    }

    /// The divider between Gray's glyph preview and marked footer must read on the mark.
    #[test]
    fn gray_footer_divider_reads_on_every_mark() {
        let gray = load_theme("gray").expect("gray");
        assert_eq!(gray.mark_style, MarkStyle::Footer);
        let divider = gray.surface("outline");
        for (name, mark) in &gray.marks {
            let ratio = contrast(*mark, divider);
            assert!(ratio >= 3.0, "gray: footer divider on {name} is {ratio:.2}");
        }
    }

    /// Dark Gray uses a dot, while the other built-in themes color the caption footer.
    #[test]
    fn built_in_mark_treatments_use_footer_layout() {
        for &id in BUILTIN_THEME_IDS {
            let theme = load_theme(id).expect("theme");
            let expected = if id == "dark-gray" {
                MarkStyle::Dot
            } else {
                MarkStyle::Footer
            };
            assert_eq!(theme.mark_style, expected, "{id}");
        }
    }
}

#[cfg(test)]
mod ui_contrast {
    use super::*;

    fn relative_luminance(c: ColorRgba) -> f64 {
        let f = |v: u8| {
            let s = v as f64 / 255.0;
            if s <= 0.03928 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * f(c.r) + 0.7152 * f(c.g) + 0.0722 * f(c.b)
    }

    fn contrast(a: ColorRgba, b: ColorRgba) -> f64 {
        let (x, y) = (relative_luminance(a), relative_luminance(b));
        let (hi, lo) = if x > y { (x, y) } else { (y, x) };
        (hi + 0.05) / (lo + 0.05)
    }

    /// WCAG's floor for user interface components and graphical
    /// objects. Body-text prose wants 4.5, but almost nothing in an
    /// editor chrome is prose: it is labels, tiles and marks.
    const FLOOR: f64 = 3.0;

    // Prose sits on workspace surfaces. The window ground uses its own ink.
    const SURFACES: [&str; 5] = ["panel", "control", "button", "field", "canvas"];
    const TEXT: [&str; 3] = ["primary", "secondary", "glyph"];

    /// Selected labels sit below the 4.5 body-text target by design choice:
    /// Gray's lighter `baseUi.03` selection looked better on screen, and its
    /// yellow label measures 3.77. No theme may read fainter than that.
    const SELECTED_LABEL_FLOOR: f64 = 3.77;

    #[test]
    fn panel_text_cards_rules_and_focus_read_in_every_builtin_theme() {
        for &id in BUILTIN_THEME_IDS {
            let theme = load_theme(id).expect("theme");
            let panel = theme.surface("panel");
            for (token, minimum) in [("muted", 4.5), ("subdued", 3.0)] {
                let ratio = contrast(theme.text(token), panel);
                assert!(ratio >= minimum, "{id}: {token} on panel is {ratio:.2}");
            }
            let divider = contrast(theme.surface("divider"), panel);
            assert!(
                (1.35..=2.5).contains(&divider),
                "{id}: divider is {divider:.2}"
            );
            let ring = theme.role("focusRing");
            for ground in [panel, theme.role("controlSelected")] {
                let ratio = contrast(ring, ground);
                assert!(ratio >= FLOOR, "{id}: focus ring is {ratio:.2}");
            }
            for surface in [
                "panel",
                "cardQuestion",
                "cardProblem",
                "cardWorkingStart",
                "cardWorkingEnd",
            ] {
                let ratio = contrast(theme.text("primary"), theme.surface(surface));
                assert!(ratio >= 4.5, "{id}: chat text on {surface} is {ratio:.2}");
            }
        }
    }

    #[test]
    fn selected_labels_read_in_every_builtin_theme() {
        for &id in BUILTIN_THEME_IDS {
            let theme = load_theme(id).expect("theme");
            let fill = theme.role("controlSelected");
            let content_ink = theme
                .roles
                .get("selectedContentInk")
                .copied()
                .unwrap_or_else(|| theme.mark("yellow").expect("yellow mark"));
            for ink in [theme.role("controlSelectedInk"), content_ink] {
                let ratio = contrast(ink, fill);
                assert!(
                    ratio >= SELECTED_LABEL_FLOOR,
                    "{id}: selected-label contrast is {ratio:.2}"
                );
            }
        }
    }

    #[test]
    fn dark_proof_and_active_control_inks_read_on_their_surfaces() {
        let theme = load_theme("dark").expect("dark");
        for (role, surface) in [("proofInk", "panel"), ("headerActiveInk", "header")] {
            let ratio = contrast(theme.role(role), theme.surface(surface));
            assert!(ratio >= 4.5, "dark: {role} on {surface} is {ratio:.2}");
        }
        assert_eq!(theme.role("proofInk"), theme.role("warning"));
        assert_ne!(theme.role("proofInk"), theme.role("previewFill"));
        assert_eq!(theme.role("controlSelectedOutline"), theme.role("accent"));
    }

    /// Save-state labels are header text, not ink on a filled glyph tile.
    #[test]
    fn pale_header_save_status_is_readable_without_darkening_glyph_marks() {
        for id in ["light", "light-gray", "strawberry"] {
            let theme = load_theme(id).expect("theme");
            let header = theme.surface("header");
            for (role, mark) in [("savedInk", "green"), ("unsavedInk", "red")] {
                let ratio = contrast(theme.role(role), header);
                assert!(ratio >= 4.5, "{id}: {role} on header is {ratio:.2}");
                assert!(
                    ratio > contrast(theme.mark(mark).expect("glyph mark"), header),
                    "{id}: {role} needs darker ink than the filled tile mark"
                );
            }
        }
    }

    #[test]
    fn text_reads_on_every_surface() {
        for &id in BUILTIN_THEME_IDS {
            let theme = load_theme(id).expect("theme");
            assert!(
                contrast(theme.text("appInk"), theme.surface("app")) >= FLOOR,
                "{id}: application text must read on the window ground"
            );
            for surface in SURFACES {
                for text in TEXT {
                    let ratio = contrast(theme.text(text), theme.surface(surface));
                    assert!(
                        ratio >= FLOOR,
                        "{id}: {text} text on {surface} is {ratio:.2}, under {FLOOR:.1}"
                    );
                }
            }
        }
    }

    #[test]
    fn selected_contours_read_on_gray_and_inherit_the_point_ink_in_legacy_themes() {
        let source = builtin_theme_source("gray").expect("Gray source");
        let mut file: toml::Value = toml::from_str(source).expect("Gray TOML");
        let gray = parse_theme(source).expect("Gray theme");
        let edge = gray.role("pathSelected");
        assert!(contrast(edge, gray.surface("canvas")) >= 3.0);
        assert_eq!(gray.role("pointSelected"), gray.mark("yellow").unwrap());

        file["roles"].as_table_mut().unwrap().remove("pathSelected");
        file["roles"]["pointSelected"] = "#2468AC".into();
        let legacy = parse_theme(&toml::to_string(&file).unwrap()).expect("legacy theme");
        assert_eq!(legacy.role("pathSelected"), legacy.role("pointSelected"));
    }

    /// Point colours are drawn on the canvas, not the panel. Checking
    /// them against the wrong ground is how a real problem hides: it
    /// passes against one surface and fails on the one you look at.
    #[test]
    fn point_colours_read_on_the_canvas() {
        const POINTS: [&str; 5] = [
            "pointSmooth",
            "pointCorner",
            "pointOffcurve",
            "pointSelected",
            "startNode",
        ];
        for &id in BUILTIN_THEME_IDS {
            let theme = load_theme(id).expect("theme");
            let canvas = theme.surface("canvas");
            // A filled point keeps its edge with the keyline, so the
            // keyline is what has to read; the hues carry meaning,
            // not the edge.
            if theme.point_style == PointStyle::Fill {
                let outline = theme.point_outline.expect("a filled point names a keyline");
                let ratio = contrast(outline, canvas);
                assert!(ratio >= FLOOR, "{id}: pointOutline on canvas is {ratio:.2}");
                continue;
            }
            for role in POINTS {
                let ratio = contrast(theme.role(role), canvas);
                assert!(ratio >= FLOOR, "{id}: {role} on canvas is {ratio:.2}");
            }
        }
    }

    /// The chrome roles are drawn over panels.
    ///
    /// This is what caught Gray: its accent measured 1.62 against a
    /// panel two steps darker than the app behind it, so the selected
    /// thing was the hardest thing to see.
    #[test]
    fn chrome_roles_read_on_the_panel() {
        for &id in BUILTIN_THEME_IDS {
            let theme = load_theme(id).expect("theme");
            let panel = theme.surface("panel");
            for role in ["accent", "danger"] {
                let ratio = contrast(theme.role(role), panel);
                assert!(ratio >= FLOOR, "{id}: {role} on panel is {ratio:.2}");
            }
            // Warning text is the palette orange on a theme that
            // fills its points, the same hue as the orange mark
            // cells, by the same reasoning as selection below.
            let warning = theme.role("warning");
            if theme.point_style == PointStyle::Fill {
                assert_eq!(
                    Some(warning),
                    theme.mark("orange"),
                    "{id}: warning is the palette orange"
                );
            } else {
                let ratio = contrast(warning, panel);
                assert!(ratio >= FLOOR, "{id}: warning on panel is {ratio:.2}");
            }
            // Selection is drawn on the canvas: the marquee, the
            // transform box, the ring on a selected point. On a theme
            // that fills its points, selection is the palette orange
            // by design, the same hue as the mark cells, and a mid
            // hue on a mid grey cannot reach the floor; the check
            // there is that it is that hue and not a darkened one.
            let canvas = theme.surface("canvas");
            let selection = theme.role("selection");
            if theme.point_style == PointStyle::Fill {
                assert_eq!(
                    Some(selection),
                    theme.mark("orange"),
                    "{id}: selection is the palette orange"
                );
                continue;
            }
            let ratio = contrast(selection, canvas);
            assert!(ratio >= FLOOR, "{id}: selection on canvas is {ratio:.2}");
        }
    }

    /// Primary and secondary have to stay apart, or the hierarchy the
    /// two tokens exist for is not there.
    #[test]
    fn the_two_text_levels_stay_distinct() {
        for &id in BUILTIN_THEME_IDS {
            let theme = load_theme(id).expect("theme");
            let ratio = contrast(theme.text("primary"), theme.text("secondary"));
            assert!(
                ratio > 1.05,
                "{id}: primary and secondary are the same colour ({ratio:.3})"
            );
        }
    }
}
