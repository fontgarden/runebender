// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Application icon geometry shared by the native and browser editors.
//!
//! Icons are authored non-destructively in `assets/icons/icons.lilufo` as open Bézier centerlines
//! with live stroke metadata and an `opsz` optical-size axis.
//! Each optical-size bucket (`12`, `14`, `16`, `20`, `24`) is expanded once through the font
//! stroke engine (`kurbo::stroke` + `linesweeper` union) and cached lock-free for painting.

use std::collections::HashMap;
use std::sync::OnceLock;

use kurbo::{Affine, BezPath, Rect};

use crate::formats::icon_lilufo;

/// One application icon: expanded, non-overlapping fill outline from `assets/icons/icons.lilufo`.
#[derive(Debug)]
pub struct Icon {
    /// The glyph's display frame in Y-down coordinates.
    pub view_box: Rect,
    /// The expanded, unioned fill outline in the same Y-down space as `view_box`.
    pub path: BezPath,
}

impl Icon {
    /// Fit this icon into a control frame without changing its proportions.
    pub fn fitted_path(&self, frame: Rect) -> BezPath {
        let source = self.view_box;
        let scale = (frame.width() / source.width()).min(frame.height() / source.height());
        let x = frame.x0 + (frame.width() - source.width() * scale) / 2.0;
        let y = frame.y0 + (frame.height() - source.height() * scale) / 2.0;
        let transform = Affine::translate((x, y))
            * Affine::scale(scale)
            * Affine::translate((-source.x0, -source.y0));
        transform * self.path.clone()
    }
}

fn build_icon_map(opsz: u16) -> HashMap<String, Icon> {
    icon_lilufo::embedded_icons_at(opsz)
        .into_iter()
        .map(|glyph| {
            (
                glyph.name,
                Icon {
                    view_box: glyph.view_box,
                    path: glyph.path,
                },
            )
        })
        .collect()
}

fn bucket_cache(opsz: u16) -> &'static HashMap<String, Icon> {
    static B12: OnceLock<HashMap<String, Icon>> = OnceLock::new();
    static B14: OnceLock<HashMap<String, Icon>> = OnceLock::new();
    static B16: OnceLock<HashMap<String, Icon>> = OnceLock::new();
    static B20: OnceLock<HashMap<String, Icon>> = OnceLock::new();
    static B24: OnceLock<HashMap<String, Icon>> = OnceLock::new();
    match opsz {
        12 => B12.get_or_init(|| build_icon_map(12)),
        14 => B14.get_or_init(|| build_icon_map(14)),
        20 => B20.get_or_init(|| build_icon_map(20)),
        24 => B24.get_or_init(|| build_icon_map(24)),
        _ => B16.get_or_init(|| build_icon_map(16)),
    }
}

/// The shared icon set at the default `16 px` optical size, keyed by glyph name.
pub fn icons() -> &'static HashMap<String, Icon> {
    bucket_cache(16)
}

/// Look up an icon evaluated at the nearest optical-size bucket for `size_px`.
pub fn icon_at_size(name: &str, size_px: f64) -> Option<&'static Icon> {
    let bucket = icon_lilufo::optical_size_bucket(size_px);
    bucket_cache(bucket).get(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::{Point, Shape as _};
    use std::path::Path;

    fn is_inked(icon: &Icon, x: f64, y: f64) -> bool {
        icon.path.winding(Point::new(x * 48.0, y * 48.0 - 768.0)) != 0
    }

    #[test]
    fn parses_and_lints_all_icons() {
        let source = Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../assets/icons/icons.lilufo"
        ));
        let doc = icon_lilufo::load_icon_document(source).expect("editable icon .lilufo loads");
        let report = icon_lilufo::lint_icon_document(&doc);
        assert!(
            report.ok && report.warnings == 0,
            "bundled icons.lilufo lint must pass cleanly: {:?}",
            report.issues
        );
        assert_eq!(doc.glyphs.len(), 65);

        let icons = icons();
        assert_eq!(icons.len(), 65);
        for name in [
            "select",
            "select-menu",
            "select-all-layers",
            "lasso",
            "shapes-menu",
            "menu-down",
            "pen",
            "hyperpen",
            "brush",
            "knife",
            "measure",
            "interpolation",
            "label",
            "shapes",
            "shape-rectangle",
            "shape-ellipse",
            "shape-metaball",
            "shape-ai",
            "flip-h",
            "flip-v",
            "rot-cw",
            "rot-ccw",
            "union",
            "subtract",
            "intersect",
            "exclude",
            "info",
            "save",
            "save-as",
            "plus",
            "minus",
            "close",
            "grid",
            "glyph-grid",
            "list",
            "eye-open",
            "eye-closed",
            "invert",
            "sidebar-open",
            "sidebar-closed",
            "sidebar-right-open",
            "sidebar-right-closed",
            "components",
            "disclosure-bullet",
            "disclosure-closed",
            "disclosure-open",
            "menu-check",
            "menu-chevron",
            "coordinate-grid",
            "coordinate-dot",
            "coordinate-dot-selected",
            "node-resize",
            "download",
            "expand",
            "contract",
            "mic",
            "send",
            "stop",
            "listening",
        ] {
            let icon = icons.get(name).unwrap_or_else(|| panic!("missing {name}"));
            assert!(!icon.path.elements().is_empty());
            assert_eq!(icon.view_box.width(), 768.0);
            assert_eq!(icon.view_box.height(), 768.0);
        }

        // Optical size compensation: 12px strokes are optically heavier in font units than 24px.
        let plus_12 = icon_at_size("plus", 12.0).expect("plus at 12");
        let plus_24 = icon_at_size("plus", 24.0).expect("plus at 24");
        assert!(
            plus_12.path.area().abs() > plus_24.path.area().abs(),
            "12px optical size should expand slightly heavier than 24px"
        );
    }

    #[test]
    fn control_icon_counters_and_states_render() {
        let icons = icons();
        let grid = &icons["grid"];
        assert!(is_inked(grid, 2.5, 4.5), "grid top-left stroke");
        assert!(!is_inked(grid, 4.75, 4.75), "grid cell interior is hollow");
        assert!(!is_inked(grid, 8.0, 8.0), "grid center gap is open");

        let eye_open = &icons["eye-open"];
        assert!(is_inked(eye_open, 8.0, 8.0), "eye-open pupil");
        assert!(!is_inked(eye_open, 4.5, 8.0), "eye-open sclera is hollow");
        assert!(is_inked(&icons["eye-closed"], 8.0, 8.0), "eye-closed slash");

        let invert = &icons["invert"];
        assert!(is_inked(invert, 5.0, 8.0), "invert left half is filled");
        assert!(!is_inked(invert, 11.0, 8.0), "invert right half is open");

        assert!(is_inked(&icons["sidebar-open"], 6.5, 8.0));
        assert!(is_inked(&icons["sidebar-closed"], 4.5, 8.0));
        for name in ["sidebar-open", "sidebar-closed"] {
            let panel = &icons[name];
            assert!(is_inked(panel, 2.5, 8.0), "{name} includes its left edge");
            assert!(is_inked(panel, 8.0, 2.5), "{name} includes its top edge");
            assert!(!is_inked(panel, 10.5, 8.0), "{name} has an open interior");
            assert!(!is_inked(panel, 1.5, 1.5), "{name} has rounded corners");
        }
        assert!(is_inked(&icons["sidebar-right-open"], 9.5, 8.0));
        assert!(is_inked(&icons["sidebar-right-closed"], 11.5, 8.0));
        for name in ["sidebar-right-open", "sidebar-right-closed"] {
            let panel = &icons[name];
            assert!(is_inked(panel, 13.5, 8.0), "{name} includes its right edge");
            assert!(is_inked(panel, 8.0, 2.5), "{name} includes its top edge");
            assert!(!is_inked(panel, 5.5, 8.0), "{name} has an open interior");
            assert!(!is_inked(panel, 14.5, 1.5), "{name} has rounded corners");
        }

        let dot = &icons["coordinate-dot"];
        assert!(is_inked(dot, 8.0, 3.0), "coordinate-dot ring");
        assert!(!is_inked(dot, 8.0, 8.0), "coordinate-dot center is hollow");
        assert!(
            is_inked(&icons["coordinate-dot-selected"], 8.0, 8.0),
            "coordinate-dot-selected is filled"
        );

        let lasso = &icons["lasso"];
        assert!(is_inked(lasso, 3.0, 6.0), "lasso loop stroke");
        assert!(!is_inked(lasso, 8.0, 6.0), "lasso loop interior is hollow");

        // Crossing '+' bars are unioned into a single winding (no double-alpha intersection).
        let plus = &icons["plus"];
        assert_eq!(plus.path.winding(Point::new(384.0, -384.0)).abs(), 1);
    }
}
