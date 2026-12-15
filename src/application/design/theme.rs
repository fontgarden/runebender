// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Colors from the shared OKLCH theme file, as peniko colors.
//!
//! The framework does not currently resolve Runebender's application theme,
//! so this module maps the shared semantic tokens once for every view.

use runebender::ui::color::ColorRgba;
use runebender::ui::theme::Theme as CoreTheme;
use std::collections::HashMap;
use xilem::Color;

fn color(c: ColorRgba) -> Color {
    Color::from_rgba8(c.r, c.g, c.b, c.a)
}

/// Native chrome follows the opaque theme ground, independently of wallpaper and blur tint.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn window_theme_for_color(background: Color) -> winit::window::Theme {
    let [red, green, blue, _] = background.components;
    let brightness = 0.2126 * red + 0.7152 * green + 0.0722 * blue;
    if brightness < 0.5 {
        winit::window::Theme::Dark
    } else {
        winit::window::Theme::Light
    }
}

/// The theme's request for the native window backdrop.
#[cfg(target_os = "macos")]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct BackdropStyle {
    /// Whether the theme asks for the backdrop at all.
    pub enabled: bool,
    /// The window ground, which an automatic appearance follows.
    pub ground: Color,
    /// The material behind the blur.
    pub material: runebender::ui::theme::BlurMaterial,
    /// Light, dark, or automatic.
    pub appearance: runebender::ui::theme::BlurAppearance,
}

thread_local! {
    /// Palettes and menu actions live on the same UI thread.
    static TRANSLUCENCY_OVERRIDE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Whether the View menu has overridden the theme's window translucency.
pub(crate) fn translucency_override() -> Option<bool> {
    TRANSLUCENCY_OVERRIDE.get()
}

/// Set the View menu override, or follow the theme again with `None`.
pub(crate) fn set_translucency_override(translucent: Option<bool>) {
    TRANSLUCENCY_OVERRIDE.set(translucent);
}

/// A resolved palette: named surfaces, text, roles, and mark colors.
#[derive(Clone)]
pub(crate) struct Palette {
    /// The installed theme whose tokens produced this palette.
    pub(crate) id: &'static str,
    pub opacity: runebender::ui::theme::Opacity,
    pub layout: runebender::ui::theme::Layout,
    pub typography: runebender::ui::theme::Typography,
    pub app: Color,
    /// Independent gray overlay for the translucent macOS window ground.
    backdrop_tint: Color,
    /// Whether the theme requests the optional macOS backdrop.
    pub blur_background: bool,
    /// Opacity of the independent tint over the native backdrop.
    blur_tint_opacity: f32,
    /// Whether the side panels let the native backdrop show through.
    blur_panels: bool,
    /// Opacity of the side panels' face over the native backdrop.
    panel_tint_opacity: f32,
    /// The side panels' face color when they are frosted.
    panel_tint: Color,
    /// The macOS material and its appearance behind the blur.
    #[cfg(target_os = "macos")]
    blur_material: runebender::ui::theme::BlurMaterial,
    #[cfg(target_os = "macos")]
    blur_appearance: runebender::ui::theme::BlurAppearance,
    /// Text on the window ground; custom themes can supply the optional `appInk` token.
    pub app_ink: Color,
    pub panel: Color,
    /// Rules between panels, sections, and groups.
    pub divider: Color,
    /// The solid title bar used when the host draws it separately from the menus.
    titlebar: Color,
    /// The recessed surface behind editor-rail tabs.
    pub tab_rail: Color,
    /// The face of an inactive editor-rail tab.
    pub inactive_tab: Color,
    /// Solid inactive tab ink, with the legacy opacity for themes that omit it.
    pub inactive_tab_ink: Color,
    /// Icon ink on the active rail tab.
    pub active_tab_ink: Color,
    /// The application menu bar and its popup surfaces.
    pub header: Color,
    /// The contrasting ink used on the header background.
    pub header_ink: Color,
    /// Optional solid ink for inactive header controls; older themes retain their opacity.
    header_muted_ink: Option<Color>,
    /// Corner radius for glyph tiles and small popups, supplied by the active theme.
    pub corner_radius: f64,
    /// Corner radius for the floating workspace panels.
    pub panel_radius: f64,
    /// A themed shadow color when panel shadows are enabled.
    pub panel_shadow: Option<Color>,
    pub shadow_offset: f64,
    shadow_panels_over_backdrop: bool,
    /// Corner radius for pressable controls and fields.
    pub control_radius: f64,
    pub control: Color,
    /// Subtle surfaces for questions, errors, and the animated progress card.
    pub question: Color,
    pub danger_wash: Color,
    pub working_tones: [Color; 2],
    /// Button face at rest.
    pub button: Color,
    /// Button face under the pointer.
    pub button_hover: Color,
    /// Button face while the pointer holds it down.
    pub button_pressed: Color,
    /// The one-pixel ring inside the control that has keyboard focus.
    pub focus_ring: Color,
    /// The theme's normal line width, in logical pixels.
    pub stroke: f64,
    /// The theme's emphasized line width, in logical pixels.
    pub stroke_emphasis: f64,
    /// Border width for floating panels (`0.0` for tonal/borderless panels).
    pub panel_stroke: f64,
    /// Border width for buttons (`0.0` for flat tonal buttons).
    pub button_stroke: f64,
    /// Border width for text inputs (`0.0` for recessed borderless fields).
    pub field_stroke: f64,
    /// Rule width for section dividers (`0.0` for whitespace-separated sections).
    pub divider_stroke: f64,
    /// Normal slider knob fill.
    pub slider_thumb: Color,
    /// Slider knob fill while focused or dragged.
    pub slider_thumb_active: Color,
    pub canvas: Color,
    /// Drawing surface independent of marker interiors and analysis overlays.
    pub edit_canvas: Color,
    /// Independent surface for the glyph outline preview in the inspector.
    pub glyph_preview: Color,
    /// The proof strip under the edit canvas, one step apart from the canvas.
    pub proof_strip: Color,
    pub field: Color,
    grid_background: Color,
    /// Neutral surface of a glyph tile.
    pub grid_cell_background: Color,
    /// Neutral caption band used in the dot and bar mark styles.
    pub grid_footer_background: Color,
    cell_shadow_color: Color,
    floating_pane_header: Color,
    slider_track_color: Color,
    pub text: Color,
    pub text_muted: Color,
    /// Ink for the document path in the footer.
    pub footer_ink: Color,
    /// Icon buttons in editor panels and footers: transformations, footer controls.
    control_ink: Color,
    /// Glyph previews and their captions in the glyph grid.
    pub glyph_ink: Color,
    pub text_subdued: Color,
    /// Control handles use the secondary text ink when the theme omits `handleLine`.
    pub handle_line: Color,
    /// The rule around a panel and a grid cell: the keyline.
    pub outline: Color,
    /// The rule around a text field, quieter than a panel's.
    pub field_outline: Color,
    roles: HashMap<String, Color>,
    marks: HashMap<String, Color>,
    pub width_colors: runebender::ui::theme::WidthColors,
    comb_stops: [Color; 3],
    mark_accents: HashMap<String, Color>,
    mark_order: Vec<String>,
    /// Whether glyph marks color the tile face rather than its outline and ink.
    pub marks_filled: bool,
    /// How glyph grid tiles apply semantic mark colors (`Border`, `Fill`, or `Footer`).
    pub mark_style: runebender::ui::theme::MarkStyle,
    /// The keyline a filled mark cell carries, when the theme names one.
    pub mark_outline: Option<Color>,
    /// The ink on a filled mark cell, when the theme names one.
    pub mark_ink: Option<Color>,
    /// The theme’s point marker treatment.
    pub point_style: runebender::ui::theme::PointStyle,
    /// The keyline around a filled point.
    pub point_outline: Option<Color>,
    /// Whether points and anchors draw an outer halo.
    pub point_halo: bool,
    /// Masonry's stock widgets in this theme, built once on first use.
    widget_properties: std::sync::OnceLock<std::sync::Arc<masonry::core::DefaultProperties>>,
}

impl Palette {
    pub(crate) fn load(theme_id: &str) -> Self {
        let mut palette = crate::application::services::themes::catalog()
            .with_current(theme_id, Self::from_theme)
            .unwrap_or_else(|| panic!("unknown Runebender theme '{theme_id}'"));
        if let Some(translucent) = translucency_override() {
            palette.blur_background = translucent;
        }
        palette
    }

    fn from_theme(id: &'static str, t: &CoreTheme) -> Self {
        let panel = color(t.surface("panel"));
        let text = color(t.text("primary"));
        // Themes written before the Curves roles use their glyph marks.
        let stop = |role: &str, mark| {
            t.roles
                .get(role)
                .copied()
                .or_else(|| t.mark(mark))
                .map(color)
                .unwrap_or(text)
        };
        Self {
            id,
            opacity: t.opacity,
            layout: t.layout,
            typography: t.typography,
            app: color(t.surface("app")),
            backdrop_tint: color(t.surface("backdropTint")),
            blur_background: t.window.blur_background,
            shadow_panels_over_backdrop: t.window.shadow_panels,
            blur_tint_opacity: t.window.blur_tint_opacity,
            blur_panels: t.window.blur_panels,
            panel_tint_opacity: t.window.panel_tint_opacity,
            panel_tint: color(t.surface("panelTint")),
            #[cfg(target_os = "macos")]
            blur_material: t.window.blur_material,
            #[cfg(target_os = "macos")]
            blur_appearance: t.window.blur_appearance,
            app_ink: color(t.text("appInk")),
            panel,
            divider: color(t.surface("divider")),
            titlebar: color(t.surface("titlebar")),
            tab_rail: color(t.surface("tabRail")),
            inactive_tab: color(t.surface("inactiveTab")),
            active_tab_ink: color(t.text("activeTabInk")),
            inactive_tab_ink: t
                .text
                .get("inactiveTabInk")
                .copied()
                .map(color)
                .unwrap_or_else(|| text.with_alpha(t.opacity.inactive_tab)),
            header: color(t.surface("header")),
            header_ink: color(t.text("headerInk")),
            header_muted_ink: t.text.get("headerMutedInk").copied().map(color),
            corner_radius: f64::from(t.geometry.radius),
            panel_radius: f64::from(t.geometry.radius_panel),
            panel_shadow: t
                .geometry
                .shadow_panel
                .then(|| color(t.surface("panelShadow")).multiply_alpha(t.geometry.shadow_opacity)),
            shadow_offset: f64::from(t.geometry.shadow_offset),
            control_radius: f64::from(t.geometry.radius_control),
            control: color(t.surface("control")),
            question: color(t.surface("cardQuestion")),
            danger_wash: color(t.surface("cardProblem")),
            working_tones: [
                color(t.surface("cardWorkingStart")),
                color(t.surface("cardWorkingEnd")),
            ],
            button: color(t.surface("button")),
            button_hover: color(t.surface("buttonHover")),
            button_pressed: color(t.surface("buttonPressed")),
            focus_ring: color(t.role("focusRing")),
            stroke: f64::from(t.geometry.stroke),
            stroke_emphasis: f64::from(t.geometry.stroke_emphasis),
            panel_stroke: f64::from(t.geometry.panel_stroke),
            button_stroke: f64::from(t.geometry.button_stroke),
            field_stroke: f64::from(t.geometry.field_stroke),
            divider_stroke: f64::from(t.geometry.divider_stroke),
            slider_thumb: color(t.surface("sliderThumb")),
            slider_thumb_active: color(t.surface("sliderThumbActive")),
            canvas: color(t.surface("canvas")),
            edit_canvas: color(t.surface("editCanvas")),
            width_colors: t.width_colors(),
            comb_stops: [
                stop("combLow", "blue"),
                stop("combMid", "purple"),
                stop("combHigh", "pink"),
            ],
            glyph_preview: color(t.surface("glyphPreview")),
            proof_strip: color(t.surface("proofStrip")),
            field: color(t.surface("field")),
            grid_background: color(t.surface("gridBackground")),
            grid_cell_background: color(t.surface("gridCellBackground")),
            grid_footer_background: color(t.surface("gridFooterBackground")),
            cell_shadow_color: color(t.surface("cellShadow")),
            floating_pane_header: color(t.surface("floatingPaneHeader")),
            slider_track_color: color(t.surface("sliderTrack")),
            text,
            text_muted: color(t.text("muted")),
            footer_ink: color(t.text("footerInk")),
            control_ink: color(t.text("controlInk")),
            glyph_ink: color(t.text("glyph")),
            text_subdued: color(t.text("subdued")),
            handle_line: color(
                t.roles
                    .get("handleLine")
                    .copied()
                    .unwrap_or_else(|| t.text("secondary")),
            ),
            outline: color(t.surface("outline")),
            field_outline: color(t.surface("fieldOutline")),
            roles: t
                .roles
                .iter()
                .map(|(k, v)| (k.clone(), color(*v)))
                .collect(),
            marks: t
                .marks
                .iter()
                .map(|(k, v)| (k.clone(), color(*v)))
                .collect(),
            mark_accents: t
                .mark_accents
                .iter()
                .map(|(k, v)| (k.clone(), color(*v)))
                .collect(),
            mark_order: t.marks.iter().map(|(k, _)| k.clone()).collect(),
            marks_filled: t.mark_style == runebender::ui::theme::MarkStyle::Fill,
            mark_style: t.mark_style,
            mark_outline: t.mark_outline.map(color),
            mark_ink: t.mark_ink.map(color),
            point_style: t.point_style,
            point_outline: t.point_outline.map(color),
            point_halo: t.point_halo,
            widget_properties: std::sync::OnceLock::new(),
        }
    }

    /// Editable fields keep their geometry on focus, including fields painted on a canvas.
    pub(crate) fn field_border(&self, focused: bool) -> (Color, f64) {
        let color = if focused {
            self.focus_ring
        } else {
            self.field_outline
        };
        (color, self.field_stroke)
    }

    /// Masonry's stock widgets dressed in this theme. The window swaps
    /// these in when the theme changes; the `Arc` stays the same for one palette.
    pub(crate) fn widget_properties(&self) -> std::sync::Arc<masonry::core::DefaultProperties> {
        self.widget_properties
            .get_or_init(|| {
                std::sync::Arc::new(crate::application::design::stock::widget_properties(self))
            })
            .clone()
    }

    pub(crate) fn field(&self) -> Color {
        self.field
    }

    /// Light or dark native title-bar styling, derived from this theme's window ground.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn window_theme(&self) -> winit::window::Theme {
        window_theme_for_color(self.app)
    }

    /// Tint the native backdrop once, beneath the opaque floating panels.
    pub(crate) fn app_background(&self) -> Color {
        if self.native_backdrop_active() {
            // Apply one independent tint over the native material, beneath all panels.
            self.backdrop_tint.with_alpha(self.blur_tint_opacity)
        } else {
            self.app
        }
    }

    /// The face of the left and right panels: the panel color, or the theme's `panelTint` at
    /// `panelTintOpacity` over the native backdrop when it sets `blurPanels`. The center
    /// panel stays solid.
    pub(crate) fn side_panel_face(&self) -> Color {
        let alpha = self.side_panel_alpha();
        if alpha < 1.0 {
            self.panel_tint.with_alpha(alpha)
        } else {
            self.panel
        }
    }

    /// How opaque side-panel surfaces are: 1 unless the theme frosts the side panels and
    /// the native backdrop is active. Surfaces drawn on a side panel scale by this too.
    pub(crate) fn side_panel_alpha(&self) -> f32 {
        self.side_panel_alpha_for_backdrop(self.native_backdrop_active())
    }

    fn side_panel_alpha_for_backdrop(&self, active: bool) -> f32 {
        if self.blur_panels && active {
            self.panel_tint_opacity
        } else {
            1.0
        }
    }

    /// Everything the native backdrop needs from the theme.
    #[cfg(target_os = "macos")]
    pub(crate) fn backdrop_style(&self) -> BackdropStyle {
        BackdropStyle {
            enabled: self.blur_background,
            ground: self.app,
            material: self.blur_material,
            appearance: self.blur_appearance,
        }
    }

    /// The window root beneath everything: clear over the native backdrop, where the
    /// gutters and title bar paint the ground themselves so no panel sits on the tint.
    pub(crate) fn window_root_background(&self) -> Color {
        if self.native_backdrop_active() {
            Color::TRANSPARENT
        } else {
            self.app
        }
    }

    /// A separate title bar shares the window tint over the native backdrop.
    pub(crate) fn titlebar_background(&self) -> Color {
        if self.native_backdrop_active() {
            self.app_background()
        } else {
            self.titlebar
        }
    }

    /// The separate title bar already paints the window tint beneath its controls.
    pub(crate) fn titlebar_control_background(&self) -> Color {
        if self.native_backdrop_active() {
            Color::TRANSPARENT
        } else {
            self.titlebar
        }
    }

    /// Suppress only the main-panel shadow when the actual native backdrop is active.
    pub(crate) fn main_panel_shadow(&self) -> Option<Color> {
        self.panel_shadow_for_backdrop(self.native_backdrop_active())
    }

    fn panel_shadow_for_backdrop(&self, active: bool) -> Option<Color> {
        if active && !self.shadow_panels_over_backdrop {
            None
        } else {
            self.panel_shadow
        }
    }

    fn native_backdrop_active(&self) -> bool {
        if !self.blur_background {
            return false;
        }
        #[cfg(target_os = "macos")]
        {
            crate::application::services::window::backdrop_active()
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }

    /// Use the theme's inactive header ink, preserving opacity in older themes.
    pub(crate) fn header_inactive_ink(&self, legacy_opacity: f32) -> Color {
        self.header_muted_ink
            .unwrap_or_else(|| self.header_ink.with_alpha(legacy_opacity))
    }

    /// The active editing tool in the header; defaults to the active header ink.
    pub(crate) fn tool_active_ink(&self) -> Color {
        self.roles
            .get("toolActiveInk")
            .copied()
            .unwrap_or_else(|| self.header_active_ink())
    }

    /// Inactive editing tools in the header; defaults to the inactive header ink.
    pub(crate) fn tool_inactive_ink(&self) -> Color {
        self.roles
            .get("toolInactiveInk")
            .copied()
            .unwrap_or_else(|| self.header_inactive_ink(self.opacity.header_keyline))
    }

    /// Active title-bar controls can use an accent independently of the document title.
    pub(crate) fn header_active_ink(&self) -> Color {
        self.roles
            .get("headerActiveInk")
            .copied()
            .unwrap_or(self.header_ink)
    }

    /// The ink of a field's placeholder: the text ink faded by the
    /// placeholder step, so the hint is lighter than typed text whatever
    /// the theme's muted step is.
    pub(crate) fn placeholder_ink(&self) -> Color {
        self.text.with_alpha(self.opacity.placeholder)
    }

    /// Empty-cell references follow the tile's ink, including selected and marked cells,
    /// but remain much fainter than real outlines and captions.
    pub(crate) fn grid_reference_ink(&self, tile_ink: Color) -> Color {
        tile_ink.with_alpha(self.opacity.grid_reference)
    }

    /// The themed background for selected rows, tiles, and controls.
    pub(crate) fn selected_bg(&self) -> Color {
        self.role("controlSelected")
    }

    /// Face of a selected glyph tile, which may sit darker than other selected controls.
    pub(crate) fn selected_cell_bg(&self) -> Color {
        self.role("cellSelectedFill")
    }

    /// A grid tile can use a different selected surface from a sidebar row.
    pub(crate) fn selected_grid_cell_bg(&self) -> Color {
        self.role("gridSelectedFill")
    }

    /// Contrasting ink for selected controls, separate from glyph and sidebar labels.
    pub(crate) fn selected_ink(&self) -> Color {
        self.role("controlSelectedInk")
    }

    /// Selected control keylines retain their previous treatment in older custom themes.
    pub(crate) fn selected_outline(&self, fallback: Color) -> Color {
        self.roles
            .get("controlSelectedOutline")
            .copied()
            .unwrap_or(fallback)
    }

    /// The selected glyph or sidebar label: the theme's `selectedContentInk`, or else GPUI's
    /// yellow mark ink.
    pub(crate) fn selected_content_ink(&self) -> Color {
        self.roles
            .get("selectedContentInk")
            .copied()
            .or_else(|| self.mark("yellow"))
            .unwrap_or_else(|| self.selected_ink())
    }

    /// Selected preview ink can be brighter than the caption or sidebar label.
    pub(crate) fn grid_selected_glyph_ink(&self, fallback: Color) -> Color {
        self.roles
            .get("gridSelectedGlyphInk")
            .copied()
            .unwrap_or(fallback)
    }

    /// The ground behind both glyph grids, recessed from the application surface.
    pub(crate) fn grid_bg(&self) -> Color {
        self.grid_background
    }

    /// The themed hard shadow beneath glyph-grid tiles.
    pub(crate) fn cell_shadow(&self) -> Color {
        self.cell_shadow_color
    }

    /// The quieter header surface used by an unmarked floating metrics card.
    pub(crate) fn floating_pane_header_bg(&self) -> Color {
        self.floating_pane_header
    }

    /// Whatever a tool draws while the pointer is down: the ink.
    pub(crate) fn tool_feedback(&self) -> Color {
        self.text
    }

    /// The ink for filled type and compact marks inside the editing workspace.
    ///
    /// Filled proof type uses the theme's preview-fill neutral, which remains
    /// quieter than Gray's shared dark ink for keylines and controls.
    pub(crate) fn editor_ink(&self) -> Color {
        self.role("previewFill")
    }

    /// A proof-local appearance derived from the current theme, never another installed theme.
    /// The reversed page keeps normal control geometry and states with a softer paper/ink pair.
    pub(crate) fn proof_page(&self, dark: bool) -> std::borrow::Cow<'_, Self> {
        if !dark {
            return std::borrow::Cow::Borrowed(self);
        }
        let mut page = self.clone();
        let paper = self
            .roles
            .get("proofDarkBackground")
            .copied()
            .unwrap_or_else(|| self.proof_ink());
        // The glyph keeps its reversed canvas ink. Use the strongest of the theme's
        // own inks for small labels and controls, which need more contrast than type proofs.
        let luminance = paper.discard_alpha().relative_luminance();
        let contrast = |color: Color| {
            let other = color.discard_alpha().relative_luminance();
            (other.max(luminance) + 0.05) / (other.min(luminance) + 0.05)
        };
        let ink =
            [self.text, self.selected_ink()]
                .into_iter()
                .fold(self.canvas, |best, candidate| {
                    if contrast(candidate) > contrast(best) {
                        candidate
                    } else {
                        best
                    }
                });
        let tone = |amount| paper.lerp_rect(ink, amount);
        let selected = tone(self.opacity.page_selection);
        page.panel = paper;
        page.canvas = paper;
        page.control = tone(self.opacity.page_control);
        page.field = tone(self.opacity.page_field);
        page.button = page.control;
        page.button_hover = tone(self.opacity.page_hover);
        page.button_pressed = selected;
        page.text = ink;
        page.text_muted = tone(self.opacity.page_muted);
        page.text_subdued = tone(self.opacity.page_subdued);
        page.control_ink = ink;
        page.outline = tone(self.opacity.page_outline);
        page.divider = tone(self.opacity.page_divider);
        page.field_outline = page.outline;
        page.focus_ring = ink;
        page.slider_track_color = page.outline;
        page.slider_thumb = page.panel;
        page.slider_thumb_active = selected;
        for (name, color) in [
            ("proofInk", self.canvas),
            ("controlSelected", selected),
            ("controlSelectedInk", ink),
            ("selectedContentInk", ink),
            ("cellSelectedFill", selected),
            ("controlSelectedOutline", page.outline),
        ] {
            page.roles.insert(name.into(), color);
        }
        page.widget_properties = std::sync::OnceLock::new();
        std::borrow::Cow::Owned(page)
    }

    /// Proof type can have its own ink without recoloring outlines in the editing canvas.
    /// Outlines of other layers and masters drawn behind the layer being edited:
    /// `layerOutline`, else the reference color.
    pub(crate) fn layer_outline(&self) -> Color {
        self.roles
            .get("layerOutline")
            .copied()
            .unwrap_or_else(|| self.role("reference"))
    }

    /// Colors of the code editor in script nodes: the theme's `code*` roles.
    pub(crate) fn code(&self) -> CodeColors {
        CodeColors {
            background: self.role("codeBackground"),
            text: self.role("codeText"),
            keyword: self.role("codeKeyword"),
            function: self.role("codeFunction"),
            type_name: self.role("codeType"),
            string: self.role("codeString"),
            number: self.role("codeNumber"),
            comment: self.role("codeComment"),
            constant: self.role("codeConstant"),
            operator: self.role("codeOperator"),
            line_number: self.role("codeLineNumber"),
            selection: self.role("codeSelection"),
        }
    }

    /// Correction strokes drawn over a proof: `proofPencil`, else the theme's red mark.
    pub(crate) fn proof_pencil_ink(&self) -> Color {
        self.roles
            .get("proofPencil")
            .copied()
            .or_else(|| self.mark("red"))
            .unwrap_or_else(|| self.role("danger"))
    }

    pub(crate) fn proof_ink(&self) -> Color {
        self.roles
            .get("proofInk")
            .copied()
            .unwrap_or_else(|| self.editor_ink())
    }

    pub(crate) fn metrics_value(&self) -> Color {
        self.roles.get("metricsValue").copied().unwrap_or(self.text)
    }

    /// The glyph mark identifies the spacing half of the floating panel.
    fn filled_metrics_header(&self) -> bool {
        self.marks_filled || self.mark_style == runebender::ui::theme::MarkStyle::Dot
    }

    pub(crate) fn floating_header_colors(&self, mark: Option<Color>) -> (Color, Color) {
        match mark {
            Some(mark) if self.filled_metrics_header() => {
                (mark, self.mark_ink.unwrap_or(self.text))
            }
            Some(mark) => (self.floating_pane_header_bg(), mark),
            None => (self.floating_pane_header_bg(), self.text),
        }
    }

    /// The neutral for a compact editor control.
    ///
    /// Gray keeps controls quieter than structural outlines and darker than
    /// filled proof type.
    pub(crate) fn editor_control_ink(&self) -> Color {
        self.control_ink
    }

    /// The themed slider rail, separate from its thumb outline.
    pub(crate) fn slider_track(&self) -> Color {
        self.slider_track_color
    }

    /// The metrics lines: their own token, never the accent.
    pub(crate) fn metrics_line(&self) -> Color {
        self.role("metricsLine")
    }

    /// Font-wide (global) or glyph-local UFO guideline color.
    pub(crate) fn guideline(&self, global: bool) -> Color {
        let base = if global {
            self.mark("red")
        } else {
            self.mark("blue")
        };
        base.unwrap_or_else(|| self.role("selection"))
            .with_alpha(self.opacity.guideline)
    }

    /// A component's fill on the canvas: the `component` role at half strength,
    /// so the outline and points drawn over it stay readable.
    pub(crate) fn component_fill(&self) -> Color {
        self.role("component").with_alpha(self.opacity.component)
    }

    /// The outer edge that separates a marker from the artwork.
    pub(crate) fn point_halo_fill(&self) -> Color {
        self.role("halo").with_alpha(self.opacity.halo)
    }

    /// Opaque teeth keep their hue when flipped over the warm thickness field.
    pub(crate) fn comb_fill(&self, t: f64) -> Color {
        Self::ramp(self.comb_stops, t)
    }

    /// Thin, reference and thick strokes share a scale in the canvas and proofs.
    pub(crate) fn thickness_fill(&self, t: f64) -> Color {
        color(self.width_colors.at(t))
    }

    /// Cross-sections and centerlines share the comb divider by default.
    pub(crate) fn width_guide(&self) -> Color {
        self.roles
            .get("thicknessGuide")
            .copied()
            .unwrap_or_else(|| self.comb_keyline())
    }

    fn ramp([low, mid, high]: [Color; 3], t: f64) -> Color {
        let u = super::px32(t.clamp(0.0, 1.0)) * 2.0;
        if u < 1.0 {
            low.lerp_rect(mid, u)
        } else {
            mid.lerp_rect(high, u - 1.0)
        }
    }

    /// Separate neighboring comb teeth without changing the canvas or marker interiors.
    pub(crate) fn comb_keyline(&self) -> Color {
        self.roles
            .get("combDivider")
            .copied()
            .unwrap_or(self.canvas)
    }

    /// A measurement endpoint stays smaller than a node at normal zoom.
    pub(crate) fn width_endpoint_radius(&self) -> f64 {
        self.stroke_emphasis * 2.0
    }

    /// The translucent fill beneath an editable glyph outline.
    ///
    /// Preserve any transparency authored in the theme.
    pub(crate) fn outline_fill(&self) -> Color {
        self.role("outlineFill")
            .multiply_alpha(self.opacity.edit_fill)
    }

    pub(crate) fn role(&self, name: &str) -> Color {
        *self
            .roles
            .get(name)
            .unwrap_or_else(|| panic!("view requested unknown theme role '{name}'"))
    }

    /// Theme mark labels with their swatch accent colors, in theme order.
    pub(crate) fn mark_list(&self) -> Vec<(String, Color)> {
        self.mark_order
            .iter()
            .filter_map(|k| self.mark_accents.get(k).map(|c| (k.clone(), *c)))
            .collect()
    }

    /// Resolve a mark container color to its brighter accent twin for small indicators
    /// (swatches, status dots, accent bars, and narrow thumbnail strips).
    pub(crate) fn mark_accent(&self, mark: Color) -> Color {
        for (name, &container) in &self.marks {
            if container == mark
                && let Some(&accent) = self.mark_accents.get(name)
            {
                return accent;
            }
        }
        mark
    }

    /// Tint the tile with its semantic mark while keeping the caption readable.
    pub(crate) fn tonal_mark_fill(&self, mark: Color) -> Color {
        self.panel
            .lerp_rect(self.mark_accent(mark), self.opacity.mark_tint)
    }

    /// Drag feedback interpolates between the resting thumb and muted ink.
    pub(crate) fn slider_drag_fill(&self) -> Color {
        self.slider_thumb
            .lerp_rect(self.text_muted, self.opacity.slider_drag)
    }

    /// Keep graph alignment dots behind nodes and wires.
    pub(crate) fn graph_grid(&self) -> Color {
        self.canvas.lerp_rect(self.outline, self.opacity.graph_grid)
    }

    /// True-hue primary ink on a `tonal_mark_fill` container, matching the mark swatch 1:1.
    pub(crate) fn tonal_mark_ink(&self, mark: Color) -> Color {
        self.mark_accent(mark)
    }

    /// Popcount tier ramp, shared with the web editor: one power of two
    /// is structural (green), two an elegant
    /// sum (yellow), three acceptable (orange), four or more a flagged
    /// correction (red).
    pub(crate) fn popcount(&self, count: u32) -> Color {
        match count {
            0 | 1 => self.role("popcount1"),
            2 => self.role("popcount2"),
            3 => self.role("popcount3"),
            _ => self.role("popcount4"),
        }
    }

    pub(crate) fn mark(&self, label: &str) -> Option<Color> {
        self.marks.get(label).copied()
    }
}

/// The code editor's colors, by what they paint.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct CodeColors {
    pub background: Color,
    pub text: Color,
    pub keyword: Color,
    pub function: Color,
    pub type_name: Color,
    pub string: Color,
    pub number: Color,
    pub comment: Color,
    pub constant: Color,
    pub operator: Color,
    pub line_number: Color,
    pub selection: Color,
}

#[cfg(test)]
mod tests {
    use super::*;
    use masonry::peniko::color::Oklch;

    #[test]
    fn curve_overlays_keep_separate_hues_and_ordered_lightness() {
        for &id in runebender::ui::theme::BUILTIN_THEME_IDS {
            let pal = Palette::load(id);
            let dark = pal.canvas.discard_alpha().relative_luminance() < 0.18;
            let [ground, line] = [pal.width_colors.unpaired, pal.width_colors.hatch].map(color);
            if id == "dark-gray" {
                let lightness = |ink: Color| ink.discard_alpha().relative_luminance();
                assert!(lightness(pal.width_guide()) > lightness(pal.thickness_fill(1.0)));
                assert!(lightness(pal.handle_line) > lightness(pal.width_guide()));
                assert!(lightness(pal.role("pathStroke")) > lightness(pal.handle_line));
                assert!(pal.opacity.heat_grid < pal.opacity.underlay);
            } else {
                assert_eq!(pal.width_guide(), pal.comb_keyline(), "{id}");
            }
            assert_ne!(ground, line, "{id}: unpaired ink needs a visible pattern");
            let mut previous = None;
            for i in 0..=16 {
                let t = f64::from(i) / 16.0;
                assert_ne!(
                    ground,
                    pal.thickness_fill(t),
                    "{id}: unpaired ground is a measured shade"
                );
                let [heat, _, warm, _] = pal.thickness_fill(t).convert::<Oklch>().components;
                let [comb, _, cool, alpha] = pal.comb_fill(t).convert::<Oklch>().components;
                assert!((0.0..110.0).contains(&warm), "{id}: heat hue {warm}");
                assert!((235.0..360.0).contains(&cool), "{id}: comb hue {cool}");
                assert_eq!(alpha, 1.0);
                if let Some((last_heat, last_comb)) = previous {
                    if dark {
                        assert!(heat > last_heat && comb > last_comb, "{id} at {t}");
                    } else {
                        assert!(heat < last_heat && comb < last_comb, "{id} at {t}");
                    }
                }
                previous = Some((heat, comb));
            }
        }
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn native_chrome_follows_the_light_and_dark_theme_families() {
        for id in ["light", "light-gray", "strawberry"] {
            assert_eq!(
                Palette::load(id).window_theme(),
                winit::window::Theme::Light
            );
        }
        for id in ["dark", "dark-gray", "gray", "campfire"] {
            assert_eq!(Palette::load(id).window_theme(), winit::window::Theme::Dark);
        }
    }

    #[test]
    fn separate_titlebar_controls_follow_their_own_surface() {
        use crate::application::design::{ControlKind, ControlStyle, Ground};

        let mut theme = runebender::ui::theme::load_theme("gray").expect("Gray theme");
        theme.window.blur_background = false;
        let titlebar = theme.surface("field");
        theme.surfaces.insert("titlebar".into(), titlebar);
        let palette = Palette::from_theme("gray", &theme);
        assert_ne!(palette.header, color(titlebar));
        assert_eq!(palette.titlebar_background(), color(titlebar));
        for selected in [false, true] {
            let tab = ControlStyle::new(&palette, ControlKind::Toggle).selected(&palette, selected);
            let native = tab.on(&palette, Ground::Titlebar);
            let menu = tab.on(&palette, Ground::Header);
            assert_eq!(native.face(false, false).fill, color(titlebar));
            assert_eq!(menu.face(false, false).fill, palette.header);
            assert_ne!(native.face(true, false).fill, menu.face(true, false).fill);
        }
    }

    #[test]
    fn divider_and_outline_follow_independent_surfaces() {
        let theme = runebender::ui::theme::load_theme("gray").expect("Gray theme");
        let palette = Palette::from_theme("gray", &theme);
        assert_ne!(theme.surface("divider"), theme.surface("outline"));
        assert_eq!(palette.divider, color(theme.surface("divider")));
        assert_eq!(palette.outline, color(theme.surface("outline")));
    }

    #[test]
    fn reversed_proof_pages_keep_distinct_inks_and_edges() {
        for &id in runebender::ui::theme::BUILTIN_THEME_IDS {
            let palette = Palette::load(id);
            let page = palette.proof_page(true);
            let contrast = |a: Color, b: Color| {
                let a = a.discard_alpha().relative_luminance();
                let b = b.discard_alpha().relative_luminance();
                (a.max(b) + 0.05) / (a.min(b) + 0.05)
            };
            assert_eq!(page.proof_ink(), palette.canvas);
            let mut previous = 1.0;
            for tone in [
                page.divider,
                page.outline,
                page.text_subdued,
                page.text_muted,
                page.text,
            ] {
                let ratio = contrast(tone, page.panel);
                assert!(ratio > previous, "{id}: reversed proof hierarchy");
                previous = ratio;
            }
            assert!(
                contrast(page.text_muted, page.panel) >= 4.5,
                "{id}: muted proof text"
            );
            assert!(
                contrast(page.focus_ring, page.selected_bg()) >= 3.0,
                "{id}: proof focus"
            );
        }
    }

    #[test]
    fn dark_gray_keeps_the_editable_silhouette_above_the_grid() {
        let pal = Palette::load("dark-gray");
        let fill = pal.outline_fill();
        // lerp_rect premultiplies both ends. Apply edit opacity only once, as the weight.
        let painted = pal
            .edit_canvas
            .lerp_rect(fill.with_alpha(1.0), fill.components[3]);
        let tones = [
            pal.edit_canvas,
            pal.role("designGridCoarse"),
            pal.metrics_line(),
            painted,
            pal.role("pathStroke"),
        ]
        .map(|ink| ink.discard_alpha().relative_luminance());
        assert!(tones.windows(2).all(|pair| pair[0] < pair[1]), "{tones:?}");
        let [canvas, _, _, body, edge] = tones;
        assert!((body + 0.05) / (canvas + 0.05) >= 2.5);
        assert!((edge + 0.05) / (body + 0.05) >= 2.0);
    }

    #[test]
    fn legacy_themes_keep_their_optional_appearance_colors() {
        let legacy = Palette::load("dark");
        assert_eq!(legacy.edit_canvas, legacy.canvas);
        for &id in runebender::ui::theme::BUILTIN_THEME_IDS {
            let mut theme = runebender::ui::theme::load_theme(id).expect("theme");
            for role in [
                "proofInk",
                "thicknessReference",
                "thicknessUnpaired",
                "thicknessHatch",
                "thicknessGuide",
                "handleLine",
                "combDivider",
                "combMid",
                "headerActiveInk",
                "controlSelectedOutline",
                "savedInk",
                "unsavedInk",
            ] {
                theme.roles.remove(role);
            }
            let palette = Palette::from_theme(id, &theme);
            assert_eq!(palette.proof_ink(), palette.editor_ink());
            assert_eq!(Some(palette.thickness_fill(0.5)), palette.mark("orange"));
            assert_ne!(palette.width_colors.unpaired, palette.width_colors.hatch);
            assert_eq!(palette.comb_keyline(), palette.canvas);
            assert_eq!(palette.width_guide(), palette.comb_keyline());
            assert_eq!(palette.handle_line, color(theme.text("secondary")));
            assert_eq!(Some(palette.comb_fill(0.5)), palette.mark("purple"));
            assert_eq!(palette.header_active_ink(), palette.header_ink);
            assert_eq!(palette.selected_outline(palette.outline), palette.outline);
            assert_eq!(
                palette.selected_outline(palette.selected_bg()),
                palette.selected_bg()
            );
        }
    }

    #[test]
    fn metrics_headers_follow_the_mark_treatment() {
        for &id in runebender::ui::theme::BUILTIN_THEME_IDS {
            let palette = Palette::load(id);
            let mark = palette.mark("green").expect("green mark");
            let (background, ink) = palette.floating_header_colors(Some(mark));
            if palette.marks_filled || id == "dark-gray" {
                assert_eq!(background, mark);
                assert_eq!(Some(ink), palette.mark_ink);
            } else {
                assert_eq!(background, palette.floating_pane_header_bg());
                assert_eq!(ink, mark);
            }
        }
    }

    #[test]
    fn custom_theme_controls_canvas_and_field_opacity() {
        let mut theme = runebender::ui::theme::load_theme_checked("dark-gray").unwrap();
        theme.opacity.edit_fill = 0.25;
        theme.opacity.placeholder = 0.33;
        let palette = Palette::from_theme("test", &theme);
        let alpha = palette.role("outlineFill").components[3];
        assert_eq!(palette.outline_fill().components[3], alpha * 0.25);
        assert_eq!(palette.placeholder_ink().components[3], 0.33);
    }

    #[test]
    fn editable_outline_fill_preserves_role_color_at_theme_opacity() {
        for &theme_id in runebender::ui::theme::BUILTIN_THEME_IDS {
            let palette = Palette::load(theme_id);
            let role = palette.role("outlineFill").components;
            let fill = palette.outline_fill().components;
            assert_eq!(&fill[..3], &role[..3]);
            assert!((fill[3] - role[3] * palette.opacity.edit_fill).abs() < f32::EPSILON);
        }
    }

    #[test]
    fn gray_editor_ink_is_quieter_than_the_structural_outline() {
        let palette = Palette::load("gray");
        assert_eq!(palette.editor_ink(), palette.role("previewFill"));
        assert_eq!(palette.editor_control_ink(), palette.control_ink);
        assert!(palette.editor_control_ink().components[0] > palette.outline.components[0]);
        assert!(palette.editor_ink().components[0] > palette.outline.components[0]);
        assert!(palette.editor_ink().components[0] > palette.editor_control_ink().components[0]);
    }

    #[test]
    fn gray_slider_track_stays_between_ink_and_control_surface() {
        let palette = Palette::load("gray");
        let track = palette.slider_track().components;
        for (component, (ink, surface)) in track[..3].iter().zip(
            palette.text_muted.components[..3]
                .iter()
                .zip(palette.control.components[..3].iter()),
        ) {
            assert!(*component > (*ink).min(*surface));
            assert!(*component < (*ink).max(*surface));
        }
    }
    #[test]
    fn side_panels_frost_only_when_the_theme_asks_and_the_backdrop_is_active() {
        let mut palette = Palette::load("gray");
        palette.blur_panels = false;
        // Without the request, panels stay solid whether or not the backdrop is active.
        assert_eq!(palette.side_panel_alpha_for_backdrop(false), 1.0);
        assert_eq!(palette.side_panel_alpha_for_backdrop(true), 1.0);
        palette.blur_panels = true;
        palette.panel_tint_opacity = 0.6;
        // A theme's request takes effect only over the native backdrop.
        assert_eq!(palette.side_panel_alpha_for_backdrop(false), 1.0);
        assert_eq!(palette.side_panel_alpha_for_backdrop(true), 0.6);
    }

    #[test]
    fn translucent_panels_can_hide_shadows_without_affecting_glyph_shadows() {
        let mut palette = Palette::load("gray");
        let glyph_shadow = palette.cell_shadow_color;
        assert!(palette.panel_shadow_for_backdrop(false).is_some());
        assert!(palette.panel_shadow_for_backdrop(true).is_none());
        palette.shadow_panels_over_backdrop = true;
        assert!(palette.panel_shadow_for_backdrop(true).is_some());
        assert_eq!(palette.cell_shadow_color, glyph_shadow);
        palette.panel_shadow = None;
        assert!(palette.panel_shadow_for_backdrop(false).is_none());
        assert!(palette.panel_shadow_for_backdrop(true).is_none());
    }
}
