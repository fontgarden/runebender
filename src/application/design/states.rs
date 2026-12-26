// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! How every pressable control looks in every state.
//!
//! A control names what it is for with a [`ControlKind`], and this table
//! answers what it looks like at rest, under the pointer, pressed,
//! selected, disabled, and with keyboard focus. Nothing else in the view
//! layer chooses a control's colors, so a new control gets every state
//! by naming a kind.
//!
//! The theme sets hover and pressed once, on the plain button: the step
//! from `surfaces.button` to `surfaces.buttonHover`, and to
//! `surfaces.buttonPressed`. Every kind takes the same lightness step
//! from its own rest face, so an inverted Primary button lightens on
//! hover by as much as an outlined one. A bare icon in a bar has no
//! face to step: a tinted tile behind it reads as a smudge with no
//! edge, so its ink takes the step instead and the ground stays put.

use masonry::peniko::color::Oklab;
use xilem::Color;

use crate::application::design::ControlSize;
use crate::application::design::theme::Palette;

/// What a pressable control is for. Closed: when a feature needs a kind
/// that is not here, add it once, with a reason, and every view has it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ControlKind {
    /// The one thing a section is for. Inverted face.
    Primary,
    /// The default button: the button face inside an outline.
    Secondary,
    /// Rare or reversible actions: muted text with no face until hovered.
    Quiet,
    /// One of a few choices, or an on/off switch: outlined at rest,
    /// inverted when selected.
    Toggle,
    /// A modifier beside a text field. Selection uses the field's active keyline.
    FieldToggle,
    /// A choice on proof paper. Selection raises the paper tone and keeps the text ink.
    PaperToggle,
    /// A word in a set of tags: a [`ControlKind::Toggle`] shaped as a
    /// pill at swatch height.
    Chip,
    /// A row in a list: no face until hovered, inverted when selected.
    Row,
    /// A section header that opens and closes: muted, and never a face.
    /// It sits inside the group's inset, so a fill would stop short of the
    /// rules and edges around it; it shows no hover or press, and folding
    /// the section is its feedback.
    Disclosure,
    /// A color swatch: the content covers the fill, so hover and pressed
    /// show as a ring around its circular face.
    Swatch,
    /// One choice in a reference-point picker. Both the hollow and filled marks
    /// use control ink over an opaque face that masks the decorative grid.
    ReferencePoint,
    /// A bare icon or word in a bar that does something: full ink, never
    /// a face. Hover and press show in the ink.
    Bare,
    /// A bare icon in a bar that is on or off, such as an editing tool or
    /// a view switch: quiet ink when off, full ink when on, never a face.
    /// Hover and press show in the ink, and the on state strengthens
    /// instead of inverting so a bar of tools stays quiet.
    Tool,
    /// A sidebar rail tab: the tab shape is its face, so hover and press
    /// show in the ink, and the open tab is the panel showing through.
    Tab,
}

/// The surface a control sits on. Kinds without a fill of their own
/// take their hover and pressed faces from it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum Ground {
    /// Panels, sidebars, and the center column's bars.
    #[default]
    Panel,
    /// The in-window menu bar and the popups attached to it.
    Header,
    /// The separate title bar with the document tabs and tools.
    Titlebar,
}

/// The colors of one state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Face {
    /// The face behind the content; transparent when the ground shows.
    pub(crate) fill: Color,
    /// The outline around the face; transparent for none.
    pub(crate) outline: Color,
    /// The color of the control's text and icons.
    pub(crate) ink: Color,
}

/// One control's resolved look: a face per state, the focus ring, and
/// its shape. Build it with [`ControlStyle::new`] and the builders, then
/// hand it to the control.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ControlStyle {
    kind: ControlKind,
    ground: Ground,
    selected: bool,
    disabled: bool,
    rest: Face,
    hover: Face,
    pressed: Face,
    focus_ring: Color,
    focus_width: f64,
    radius: f64,
    stroke: f64,
}

impl ControlStyle {
    /// The look of an unselected, enabled control of `kind` on a panel.
    pub(crate) fn new(pal: &Palette, kind: ControlKind) -> Self {
        Self::resolve(pal, kind, Ground::Panel, false, false)
    }

    /// The same control drawn selected, or not.
    #[must_use]
    pub(crate) fn selected(self, pal: &Palette, selected: bool) -> Self {
        Self::resolve(pal, self.kind, self.ground, selected, self.disabled)
    }

    /// The same control drawn disabled, or not.
    #[must_use]
    pub(crate) fn disabled(self, pal: &Palette, disabled: bool) -> Self {
        Self::resolve(pal, self.kind, self.ground, self.selected, disabled)
    }

    /// The same control on another ground.
    #[must_use]
    pub(crate) fn on(self, pal: &Palette, ground: Ground) -> Self {
        Self::resolve(pal, self.kind, ground, self.selected, self.disabled)
    }

    /// A bare control painted by hand on a surface the theme does not name,
    /// such as a graph node's colored title bar. It rests as `ink` on
    /// `fill`, and hover and press shade `fill` by the theme's button steps.
    pub(crate) fn on_surface(pal: &Palette, fill: Color, ink: Color) -> Self {
        let mut style = Self::resolve(pal, ControlKind::Bare, Ground::Panel, false, false);
        let face = |fill| Face {
            fill,
            outline: Color::TRANSPARENT,
            ink,
        };
        style.rest = face(Color::TRANSPARENT);
        style.hover = face(shift(
            fill,
            lightness(pal.button_hover) - lightness(pal.button),
        ));
        style.pressed = face(shift(
            fill,
            lightness(pal.button_pressed) - lightness(pal.button),
        ));
        style
    }

    fn resolve(
        pal: &Palette,
        kind: ControlKind,
        ground: Ground,
        selected: bool,
        disabled: bool,
    ) -> Self {
        let none = Color::TRANSPARENT;
        let (outlined, inverted) = match ground {
            Ground::Panel => (
                Face {
                    fill: pal.button,
                    outline: pal.outline,
                    ink: pal.text,
                },
                Face {
                    fill: pal.selected_bg(),
                    outline: pal.selected_outline(pal.outline),
                    ink: pal.selected_ink(),
                },
            ),
            // Header controls brighten their keyline and ink when selected.
            Ground::Header | Ground::Titlebar => {
                let fill = if ground == Ground::Titlebar {
                    pal.titlebar_control_background()
                } else {
                    pal.header
                };
                (
                    Face {
                        fill,
                        outline: pal.header_inactive_ink(pal.opacity.header_keyline),
                        ink: pal.header_inactive_ink(pal.opacity.header_ink),
                    },
                    Face {
                        fill,
                        outline: pal.selected_outline(pal.header_active_ink()),
                        ink: pal.header_active_ink(),
                    },
                )
            }
        };
        let (ground_fill, bare_ink, bare_strong) = match ground {
            Ground::Panel => (pal.panel, pal.text_subdued, pal.editor_control_ink()),
            Ground::Header => (pal.header, pal.tool_inactive_ink(), pal.tool_active_ink()),
            Ground::Titlebar => (
                pal.titlebar_background(),
                pal.tool_inactive_ink(),
                pal.tool_active_ink(),
            ),
        };
        let bare = |ink| Face {
            fill: none,
            outline: none,
            ink,
        };
        let hover_step = lightness(pal.button_hover) - lightness(pal.button);
        let rest = match (kind, selected) {
            (ControlKind::Primary, _) => inverted,
            (ControlKind::Secondary, _) => outlined,
            (ControlKind::Quiet, _) => bare(pal.text_muted),
            (ControlKind::Toggle | ControlKind::Chip, false) => match ground {
                Ground::Panel => Face {
                    outline: pal.field_outline,
                    ink: pal.text_muted,
                    ..outlined
                },
                Ground::Header | Ground::Titlebar => outlined,
            },
            (ControlKind::Toggle | ControlKind::Chip, true) => inverted,
            (ControlKind::FieldToggle | ControlKind::PaperToggle, false) => outlined,
            (ControlKind::FieldToggle, true) => Face {
                outline: pal.field_border(true).0,
                ..outlined
            },
            (ControlKind::PaperToggle, true) => Face {
                fill: pal.button_hover,
                ..outlined
            },
            (ControlKind::Row, false) => bare(pal.text),
            // A selected row uses the selected glyph tile's face, so one selection color
            // runs through the sidebar and the grid.
            (ControlKind::Row, true) => Face {
                fill: pal.selected_cell_bg(),
                outline: pal.outline,
                ink: pal.selected_content_ink(),
            },
            (ControlKind::Disclosure, _) => bare(pal.text_muted),
            // Swatches paint their own crisp circular ring in `ControlWidget::paint` so rest,
            // hover, press, and selection share one centered circle diameter.
            (ControlKind::Swatch, false) => Face {
                fill: none,
                outline: none,
                ink: pal.text,
            },
            (ControlKind::Swatch, true) => Face {
                fill: none,
                outline: pal.text,
                ink: pal.text,
            },
            (ControlKind::ReferencePoint, _) => Face {
                fill: pal.field(),
                outline: none,
                ink: bare_strong,
            },
            (ControlKind::Bare, _) => bare(bare_strong),
            (ControlKind::Tool, false) => bare(bare_ink),
            (ControlKind::Tool, true) => bare(bare_strong),
            (ControlKind::Tab, false) => Face {
                fill: pal.inactive_tab,
                outline: pal.outline,
                ink: pal.inactive_tab_ink,
            },
            // The open tab takes the panel's own face, so it reads as part of the panel.
            (ControlKind::Tab, true) => Face {
                fill: pal.side_panel_face(),
                outline: pal.outline,
                ink: pal.active_tab_ink,
            },
        };
        // A face with no fill shows the ground, so its states start there.
        let base = if rest.fill.components[3] == 0.0 {
            ground_fill
        } else {
            rest.fill
        };
        let pressed_step = lightness(pal.button_pressed) - lightness(pal.button);
        let (hover, pressed) = if kind == ControlKind::Tab {
            // The tab shape stays; the icon brightens to the open tab's ink.
            let lit = Face {
                ink: pal.active_tab_ink,
                ..rest
            };
            (
                lit,
                Face {
                    fill: shift(base, pressed_step),
                    ..lit
                },
            )
        } else if kind == ControlKind::PaperToggle && selected {
            (
                Face {
                    fill: pal.button_pressed,
                    ..rest
                },
                Face {
                    fill: pal.button,
                    ..rest
                },
            )
        } else if kind == ControlKind::Disclosure {
            // No state paints: the header reads as part of the group.
            (rest, rest)
        } else if kind == ControlKind::Row && !selected {
            // Material 3 state layer for unselected sidebar rows: subtle borderless tint on hover/press
            // so hover is unmistakably distinct from the solid, outlined selected row.
            (
                Face {
                    fill: pal.text.with_alpha(pal.opacity.row_hover),
                    outline: none,
                    ..rest
                },
                Face {
                    fill: pal.text.with_alpha(pal.opacity.row_press),
                    outline: none,
                    ..rest
                },
            )
        } else if matches!(kind, ControlKind::Bare | ControlKind::Tool) {
            // The ground shows through, so the ink takes the steps. An ink
            // already at the end of the lightness range steps the other way.
            let l = lightness(rest.ink);
            let reach = hover_step.abs().max(pressed_step.abs());
            let sign = if l + reach > 1.0 || l - reach < 0.0 {
                if l > 0.5 { -1.0 } else { 1.0 }
            } else {
                1.0
            };
            (
                Face {
                    ink: shift(rest.ink, sign * hover_step),
                    ..rest
                },
                Face {
                    ink: shift(rest.ink, sign * pressed_step),
                    ..rest
                },
            )
        } else if kind == ControlKind::Swatch {
            if selected {
                (
                    Face {
                        fill: pal.text.with_alpha(pal.opacity.row_hover),
                        ..rest
                    },
                    Face {
                        fill: pal.text.with_alpha(pal.opacity.row_press),
                        ..rest
                    },
                )
            } else {
                (
                    Face {
                        outline: pal.text_muted,
                        ..rest
                    },
                    Face {
                        outline: pal.text,
                        ..rest
                    },
                )
            }
        } else if kind == ControlKind::ReferencePoint {
            // The content covers any fill, so the states draw on the edge.
            (
                Face {
                    outline: pal.text_muted,
                    ..rest
                },
                Face {
                    outline: pal.text,
                    ..rest
                },
            )
        } else {
            (
                Face {
                    fill: shift(base, hover_step),
                    outline: if kind == ControlKind::Row {
                        pal.outline
                    } else {
                        rest.outline
                    },
                    ..rest
                },
                Face {
                    fill: shift(base, pressed_step),
                    outline: if kind == ControlKind::Row {
                        pal.outline
                    } else {
                        rest.outline
                    },
                    ..rest
                },
            )
        };
        let (rest, hover, pressed) = if disabled {
            let quiet = |face: Face| Face {
                ink: face.ink.multiply_alpha(pal.opacity.disabled),
                outline: face.outline.multiply_alpha(pal.opacity.disabled),
                ..face
            };
            // A disabled control does not answer the pointer.
            (quiet(rest), quiet(rest), quiet(rest))
        } else {
            (rest, hover, pressed)
        };
        let radius = match kind {
            // Sidebar selection rows use half the control radius, as the theme documents.
            ControlKind::Row | ControlKind::Disclosure => pal.control_radius * 0.5,
            ControlKind::Chip => ControlSize::Swatch.px() / 2.0,
            ControlKind::Swatch | ControlKind::ReferencePoint => ControlSize::Touch.px() / 2.0,
            _ => pal.control_radius,
        };
        Self {
            kind,
            ground,
            selected,
            disabled,
            rest,
            hover,
            pressed,
            focus_ring: pal.focus_ring,
            focus_width: pal.stroke_emphasis.max(pal.stroke),
            radius,
            stroke: if kind == ControlKind::FieldToggle {
                pal.field_stroke
            } else {
                pal.stroke
            },
        }
    }

    /// The face for the pointer's relation to the control.
    pub(crate) fn face(&self, hovered: bool, pressed: bool) -> Face {
        match (hovered, pressed) {
            (true, true) => self.pressed,
            (true, false) => self.hover,
            // A press dragged off the control shows it will not click.
            (false, _) => self.rest,
        }
    }

    /// The ink for the control's content: text, icons, and markers.
    pub(crate) fn ink(&self) -> Color {
        self.rest.ink
    }

    /// A quieter ink for secondary content in the same control, such as a
    /// row's trailing count.
    pub(crate) fn secondary_ink(&self, pal: &Palette) -> Color {
        if self.selected {
            self.rest.ink
        } else {
            pal.text_muted
        }
    }

    /// The color of the keyboard focus ring.
    pub(crate) fn focus_ring(&self) -> Color {
        self.focus_ring
    }

    /// Width of the inset ring used for keyboard focus.
    pub(crate) fn focus_width(&self) -> f64 {
        self.focus_width
    }

    pub(crate) fn with_radius(mut self, radius: f64) -> Self {
        self.radius = radius;
        self
    }

    /// The corner radius.
    pub(crate) fn radius(&self) -> f64 {
        self.radius
    }

    /// The outline width.
    pub(crate) fn stroke(&self) -> f64 {
        self.stroke
    }

    /// The semantic kind of control this style describes.
    pub(crate) fn kind(&self) -> ControlKind {
        self.kind
    }

    /// Whether the control is drawn disabled.
    pub(crate) fn is_disabled(&self) -> bool {
        self.disabled
    }

    /// Whether the control is drawn selected.
    pub(crate) fn is_selected(&self) -> bool {
        self.selected
    }

    /// Whether the kind is an on/off control, which assistive technology
    /// reports as toggled.
    pub(crate) fn is_selectable(&self) -> bool {
        matches!(
            self.kind,
            ControlKind::Toggle
                | ControlKind::FieldToggle
                | ControlKind::PaperToggle
                | ControlKind::Chip
                | ControlKind::Row
                | ControlKind::Swatch
                | ControlKind::ReferencePoint
                | ControlKind::Tool
                | ControlKind::Tab
        )
    }
}

/// Oklab lightness, 0 to 1.
fn lightness(color: Color) -> f32 {
    color.convert::<Oklab>().components[0]
}

/// `color` made lighter by `step` in Oklab lightness, or darker for a negative step.
fn shift(color: Color, step: f32) -> Color {
    color.map_lightness(|l| (l + step).clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    const KINDS: [ControlKind; 14] = [
        ControlKind::Primary,
        ControlKind::Secondary,
        ControlKind::Quiet,
        ControlKind::Toggle,
        ControlKind::Chip,
        ControlKind::FieldToggle,
        ControlKind::PaperToggle,
        ControlKind::Row,
        ControlKind::Disclosure,
        ControlKind::Swatch,
        ControlKind::ReferencePoint,
        ControlKind::Bare,
        ControlKind::Tool,
        ControlKind::Tab,
    ];

    #[test]
    fn every_kind_in_every_theme_shows_hover_and_pressed() {
        for id in crate::application::services::themes::catalog().ids() {
            let pal = Palette::load(id);
            for kind in KINDS {
                for selected in [false, true] {
                    for ground in [Ground::Panel, Ground::Header, Ground::Titlebar] {
                        let style = ControlStyle::new(&pal, kind)
                            .on(&pal, ground)
                            .selected(&pal, selected);
                        let rest = style.face(false, false);
                        let hover = style.face(true, false);
                        let pressed = style.face(true, true);
                        // A section header shows no state at all.
                        if kind == ControlKind::Disclosure {
                            assert_eq!(rest, hover, "{id} Disclosure hover");
                            assert_eq!(rest, pressed, "{id} Disclosure pressed");
                            continue;
                        }
                        // The open tab already shows the lit ink, so only its press shows.
                        if !(kind == ControlKind::Tab && selected) {
                            assert_ne!(rest, hover, "{id} {kind:?} selected={selected} hover");
                        }
                        assert_ne!(hover, pressed, "{id} {kind:?} selected={selected} pressed");
                        assert_ne!(rest, pressed, "{id} {kind:?} selected={selected} press");
                    }
                }
            }
        }
    }

    #[test]
    fn selectable_rows_outline_selection_and_keep_the_selected_ink() {
        let pal = Palette::load("gray");
        for selected in [false, true] {
            let style = ControlStyle::new(&pal, ControlKind::Row).selected(&pal, selected);
            let hover = style.face(true, false);
            assert_eq!(
                hover.outline,
                if selected {
                    pal.outline
                } else {
                    Color::TRANSPARENT
                }
            );
            assert_eq!(hover.ink, style.ink());
            let disabled = style.disabled(&pal, true);
            assert_eq!(disabled.face(true, false), disabled.face(false, false));
        }
    }

    #[test]
    fn reference_marks_read_on_every_bundled_panel() {
        for &id in runebender::ui::theme::BUILTIN_THEME_IDS {
            let pal = Palette::load(id);
            let style = ControlStyle::new(&pal, ControlKind::ReferencePoint);
            for selected in [false, true] {
                let face = style.selected(&pal, selected).face(false, false);
                let ink = face.ink.discard_alpha().relative_luminance();
                let ground = face.fill.discard_alpha().relative_luminance();
                let contrast = (ink.max(ground) + 0.05) / (ink.min(ground) + 0.05);
                assert!(
                    contrast >= 3.0,
                    "{id} reference selected={selected}: {contrast:.2}"
                );
            }
        }
    }

    #[test]
    fn bare_icons_keep_the_ground_and_move_their_ink() {
        for id in crate::application::services::themes::catalog().ids() {
            let pal = Palette::load(id);
            for kind in [ControlKind::Bare, ControlKind::Tool] {
                for ground in [Ground::Panel, Ground::Header, Ground::Titlebar] {
                    let style = ControlStyle::new(&pal, kind).on(&pal, ground);
                    let rest = style.face(false, false);
                    let hover = style.face(true, false);
                    let pressed = style.face(true, true);
                    assert_eq!(hover.fill, Color::TRANSPARENT, "{id} {kind:?} hover fill");
                    assert_eq!(pressed.fill, Color::TRANSPARENT, "{id} {kind:?} press fill");
                    assert_ne!(hover.ink, rest.ink, "{id} {kind:?} hover ink");
                    assert_ne!(pressed.ink, hover.ink, "{id} {kind:?} press ink");
                    let disabled = style.disabled(&pal, true).face(false, false);
                    assert_eq!(
                        disabled.outline, rest.outline,
                        "{id} {kind:?} disabled outline"
                    );
                    assert!(disabled.ink.components[3] < rest.ink.components[3]);
                }
            }
        }
    }

    #[test]
    fn a_control_on_a_colored_surface_shades_that_surface() {
        for id in crate::application::services::themes::catalog().ids() {
            let pal = Palette::load(id);
            let fill = pal.selected_bg();
            let style = ControlStyle::on_surface(&pal, fill, pal.text);
            assert_eq!(style.face(false, false).fill, Color::TRANSPARENT);
            let hover = style.face(true, false).fill;
            let pressed = style.face(true, true).fill;
            assert_ne!(hover, fill);
            assert_ne!(pressed, hover);
            assert_eq!(style.face(true, false).ink, pal.text);
        }
    }

    #[test]
    fn a_disabled_control_does_not_answer_the_pointer() {
        let pal = Palette::load("gray");
        let style = ControlStyle::new(&pal, ControlKind::Secondary).disabled(&pal, true);
        assert_eq!(style.face(false, false), style.face(true, false));
        assert_eq!(style.face(false, false), style.face(true, true));
        assert!(style.ink().components[3] < pal.text.components[3]);
    }

    #[test]
    fn selected_toggles_and_primaries_share_the_inverted_face() {
        let pal = Palette::load("gray");
        let primary = ControlStyle::new(&pal, ControlKind::Primary);
        let toggle = ControlStyle::new(&pal, ControlKind::Toggle).selected(&pal, true);
        assert_eq!(primary.face(false, false), toggle.face(false, false));
    }
}
