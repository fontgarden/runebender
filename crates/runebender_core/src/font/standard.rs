// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Switchable font design standards (`Font.Garden` default and `Google Fonts`) and orthogonal
//! drawing styles.
//!
//! Each standard pairs a compiled-in JSON specification with a Markdown engineering brief mirrored
//! in `docs/standards/v1/`.

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;
use std::sync::OnceLock;

use lilufo::model::{DesignSystem, FORMAT_VERSION, GridSpec, ScriptDesign, VerticalZone};
use serde::{Deserialize, Serialize};

use super::model::font_info::{CanonicalFontInfo, CanonicalOpenTypeMetrics};
use super::project::Project;

/// Base URL of the versioned remote design standards registry on `runebender.org`.
pub const REMOTE_STANDARDS_BASE_URL: &str = "https://runebender.org/standards/v1";

/// Built-in font design standards that govern UPM, metric zones, coordinate grids, and defaults.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum DesignStandard {
    /// Virtua Grotesk dyadic `1024 UPM` (`8`-unit structural grid, `2`-unit optical subgrid).
    #[default]
    FontGarden,
    /// Google Fonts `1000 UPM` (`1`-unit integer coordinate grid, `GF_Latin_Core` baseline).
    GoogleFonts,
}

/// Orthogonal outline styling preference independent of the metric and grid standard.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum DesignStyle {
    /// All-smooth organic curves with zero sharp corners and G2 fairing.
    #[default]
    Organic,
    /// Crisp structural corners and straight H/V stems on the structural grid.
    Geometric,
    /// Geometric construction with 45-degree dyadic chamfers on sharp outer corners.
    Chamfered,
    /// Clean monoline smooth contours (paired with centerline stroke workflows).
    Monoline,
}

/// OpenType vertical line-box and vendor defaults for a [`DesignStandard`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenTypeLineBoxSpec {
    /// `OS/2.sTypoAscender`.
    pub typo_ascender: i32,
    /// `OS/2.sTypoDescender`.
    pub typo_descender: i32,
    /// `OS/2.sTypoLineGap`.
    pub typo_line_gap: i32,
    /// `hhea.ascender`.
    pub hhea_ascender: i32,
    /// `hhea.descender`.
    pub hhea_descender: i32,
    /// `hhea.lineGap`.
    pub hhea_line_gap: i32,
    /// Whether `OS/2.fsSelection` bit 7 (`USE_TYPO_METRICS`) is enabled.
    pub use_typo_metrics: bool,
    /// Optional 4-byte `OS/2.achVendID` default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor_id: Option<String>,
}

/// Coordinate grid, nudge, and continuity defaults for a [`DesignStandard`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StandardGridSpec {
    /// Uniform coordinate modulus for single-tier standards (for example `1`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modulus: Option<u16>,
    /// Primary structural grid step for two-tier dyadic standards (for example `8`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structure_step: Option<u16>,
    /// Secondary optical subgrid step for two-tier dyadic standards (for example `2`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub optical_step: Option<u16>,
    /// Advance-width quantization quantum in font units (`8` or `1`).
    pub width_step: u16,
    /// Default interactive editor grid spacing in font units (`2.0` or `1.0`).
    pub editor_grid_spacing: f64,
    /// Default Shift + Arrow nudge distance in font units (`8.0` or `4.0`).
    pub shift_nudge: f64,
    /// Default Command + Shift + Arrow nudge distance in font units (`64.0` or `32.0`).
    pub command_nudge: f64,
    /// Whether off-curve handles may leave the finest declared grid step.
    pub allow_off_grid_handles: bool,
    /// Default curve continuity target (`"g2"`).
    pub continuity_default: String,
}

impl StandardGridSpec {
    /// Finest coordinate quantum declared by this standard in font units.
    pub fn finest_step(&self) -> u16 {
        self.optical_step
            .or(self.structure_step)
            .or(self.modulus)
            .filter(|&step| step > 0)
            .unwrap_or(1)
    }
}

/// Typed specification loaded from a standard's canonical `standard.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StandardSpec {
    /// Canonical lowercase identifier (`"font-garden"` or `"google-fonts"`).
    pub id: String,
    /// Short display name (`"Font.Garden"` or `"Google Fonts"`).
    pub name: String,
    /// Menu label (`"Font.Garden (1024 UPM)"` or `"Google Fonts (1000 UPM)"`).
    pub menu_title: String,
    /// Units per em.
    pub upm: u16,
    /// Default cap height in font units.
    pub cap_height: i32,
    /// Default ascender in font units.
    pub ascender: i32,
    /// Default x-height in font units.
    pub x_height: i32,
    /// Default descender in font units (negative).
    pub descender: i32,
    /// Default optical overshoot in font units.
    pub overshoot: i32,
    /// Placeholder advance width for new glyphs in font units.
    pub default_width: i32,
    /// Placeholder advance width for the `space` glyph in font units.
    pub space_width: i32,
    /// OpenType vertical line-box and vendor defaults.
    pub open_type_line_box: OpenTypeLineBoxSpec,
    /// Coordinate grid, nudge, and continuity defaults.
    pub grid: StandardGridSpec,
    /// Whether Save As on untitled documents defaults to `.lilufo`.
    pub prefer_lilufo_save: bool,
}

/// Specimen-calibrated vertical metrics snapped to a [`DesignStandard`]'s grid.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CalibratedStandardMetrics {
    /// Units per em.
    pub upm: f64,
    /// Cap height in font units.
    pub cap_height: f64,
    /// Ascender in font units.
    pub ascender: f64,
    /// X-height in font units, snapped to the standard's structural grid.
    pub x_height: f64,
    /// Descender in font units (negative), snapped to the standard's structural grid.
    pub descender: f64,
}

const FONT_GARDEN_JSON: &str =
    include_str!("../../../../assets/standards/font-garden/standard.json");
const FONT_GARDEN_MD: &str =
    include_str!("../../../../assets/standards/font-garden/standard.context.md");
const GOOGLE_FONTS_JSON: &str =
    include_str!("../../../../assets/standards/google-fonts/standard.json");
const GOOGLE_FONTS_MD: &str =
    include_str!("../../../../assets/standards/google-fonts/standard.context.md");

impl DesignStandard {
    /// All built-in design standards in menu order.
    pub const ALL: &'static [Self] = &[Self::FontGarden, Self::GoogleFonts];

    /// Canonical kebab-case identifier.
    pub const fn id(self) -> &'static str {
        match self {
            Self::FontGarden => "font-garden",
            Self::GoogleFonts => "google-fonts",
        }
    }

    /// Short display name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::FontGarden => "Font.Garden",
            Self::GoogleFonts => "Google Fonts",
        }
    }

    /// Menu title shown in the File > Design Standard submenu.
    pub const fn menu_title(self) -> &'static str {
        match self {
            Self::FontGarden => "Font.Garden (1024 UPM)",
            Self::GoogleFonts => "Google Fonts (1000 UPM)",
        }
    }

    /// Context entry name exposed in [`crate::automation::context::Layer::Default`].
    pub const fn context_name(self) -> &'static str {
        match self {
            Self::FontGarden => "standard-font-garden",
            Self::GoogleFonts => "standard-google-fonts",
        }
    }

    /// Compiled-in JSON specification source text.
    pub const fn spec_json(self) -> &'static str {
        match self {
            Self::FontGarden => FONT_GARDEN_JSON,
            Self::GoogleFonts => GOOGLE_FONTS_JSON,
        }
    }

    /// Compiled-in Markdown engineering brief.
    pub const fn context_markdown(self) -> &'static str {
        match self {
            Self::FontGarden => FONT_GARDEN_MD,
            Self::GoogleFonts => GOOGLE_FONTS_MD,
        }
    }

    /// Decoded static specification for this standard.
    pub fn spec(self) -> &'static StandardSpec {
        match self {
            Self::FontGarden => {
                static SPEC: OnceLock<StandardSpec> = OnceLock::new();
                SPEC.get_or_init(|| {
                    serde_json::from_str(FONT_GARDEN_JSON)
                        .expect("font-garden standard.json parses")
                })
            }
            Self::GoogleFonts => {
                static SPEC: OnceLock<StandardSpec> = OnceLock::new();
                SPEC.get_or_init(|| {
                    serde_json::from_str(GOOGLE_FONTS_JSON)
                        .expect("google-fonts standard.json parses")
                })
            }
        }
    }

    /// Detect the design standard of an open [`Project`].
    ///
    /// Inspects a bound `.lilufo` source's `design.json` grid when available, then falls back to
    /// the active or default source's `units_per_em` (`1024.0` -> `FontGarden`, `1000.0` ->
    /// `GoogleFonts`, defaulting to `FontGarden`).
    pub fn detect_for_project(project: &Project) -> Self {
        let source_id = project
            .source_id(project.active_source_index())
            .or_else(|| project.document_sources().next().map(|source| source.id()));
        let upm = source_id
            .and_then(|id| project.document_font_info(id))
            .and_then(|info| info.metrics.units_per_em);

        #[cfg(not(target_arch = "wasm32"))]
        if let Some(foreign) = project.foreign_source()
            && let Some(detected) = detect_from_lilufo_path(&foreign.path)
        {
            return detected;
        }

        match upm {
            Some(upm) if (upm - 1024.0).abs() < 0.5 => Self::FontGarden,
            Some(upm) if (upm - 1000.0).abs() < 0.5 => Self::GoogleFonts,
            None => Self::GoogleFonts,
            Some(_) => Self::FontGarden,
        }
    }

    /// Calibrate vertical metrics from measured specimen pixel heights, snapping to this
    /// standard's structural grid.
    pub fn calibrate_specimen_metrics(
        self,
        cap_px: Option<f64>,
        x_px: Option<f64>,
        desc_px: Option<f64>,
    ) -> CalibratedStandardMetrics {
        let valid_pos = |v: Option<f64>| v.filter(|val| val.is_finite() && *val > 0.0);
        match self {
            Self::FontGarden => {
                let x_height = match (valid_pos(cap_px), valid_pos(x_px)) {
                    (Some(cap), Some(x)) => (((x / cap) * 768.0) / 8.0).round() * 8.0,
                    _ => 576.0,
                };
                let descender = match (
                    valid_pos(cap_px),
                    desc_px.filter(|d| d.is_finite() && *d != 0.0),
                ) {
                    (Some(cap), Some(desc)) => {
                        let scaled = (((-desc.abs() / cap) * 768.0) / 8.0).floor() * 8.0;
                        scaled.min(-256.0)
                    }
                    _ => -256.0,
                };
                CalibratedStandardMetrics {
                    upm: 1024.0,
                    cap_height: 768.0,
                    ascender: 768.0,
                    x_height,
                    descender,
                }
            }
            Self::GoogleFonts => {
                let x_height = match (valid_pos(cap_px), valid_pos(x_px)) {
                    (Some(cap), Some(x)) => ((x / cap) * 700.0).round(),
                    _ => 500.0,
                };
                CalibratedStandardMetrics {
                    upm: 1000.0,
                    cap_height: 700.0,
                    ascender: 800.0,
                    x_height,
                    descender: -200.0,
                }
            }
        }
    }

    /// Apply this standard's default metrics and OpenType line box to `info`.
    pub fn apply_to_font_info(self, info: &mut CanonicalFontInfo) {
        let spec = self.spec();
        info.metrics.units_per_em = Some(f64::from(spec.upm));
        info.metrics.ascender = Some(f64::from(spec.ascender));
        info.metrics.descender = Some(f64::from(spec.descender));
        info.metrics.x_height = Some(f64::from(spec.x_height));
        info.metrics.cap_height = Some(f64::from(spec.cap_height));

        let line_box = &spec.open_type_line_box;
        info.open_type_metrics = CanonicalOpenTypeMetrics {
            typo_ascender: Some(line_box.typo_ascender),
            typo_descender: Some(line_box.typo_descender),
            typo_line_gap: Some(line_box.typo_line_gap),
            hhea_ascender: Some(line_box.hhea_ascender),
            hhea_descender: Some(line_box.hhea_descender),
            hhea_line_gap: Some(line_box.hhea_line_gap),
            ..info.open_type_metrics.clone()
        };
        if line_box.use_typo_metrics {
            let bits = info.open_type.fs_selection.get_or_insert_with(Vec::new);
            if !bits.contains(&7) {
                bits.push(7);
            }
        }
        if let Some(vendor) = &line_box.vendor_id {
            info.open_type.vendor_id = Some(vendor.clone());
        } else if info.open_type.vendor_id.as_deref() == Some("FGDN") {
            info.open_type.vendor_id = None;
        }
    }

    /// Build a `lilufo` `design.json` document describing this standard's grid and zones.
    pub fn to_lilufo_design_system(self, font_info: Option<&CanonicalFontInfo>) -> DesignSystem {
        let spec = self.spec();
        let cap_height = font_info
            .and_then(|fi| fi.metrics.cap_height)
            .unwrap_or_else(|| f64::from(spec.cap_height));
        let x_height = font_info
            .and_then(|fi| fi.metrics.x_height)
            .unwrap_or_else(|| f64::from(spec.x_height));
        let descender = font_info
            .and_then(|fi| fi.metrics.descender)
            .unwrap_or_else(|| f64::from(spec.descender));
        let overshoot = f64::from(spec.overshoot);

        let mut zones = BTreeMap::new();
        zones.insert(
            "cap_height".to_owned(),
            VerticalZone {
                y: cap_height,
                overshoot,
            },
        );
        zones.insert(
            "x_height".to_owned(),
            VerticalZone {
                y: x_height,
                overshoot,
            },
        );
        zones.insert(
            "baseline".to_owned(),
            VerticalZone {
                y: 0.0,
                overshoot: -overshoot,
            },
        );
        zones.insert(
            "descender".to_owned(),
            VerticalZone {
                y: descender,
                overshoot: -overshoot,
            },
        );

        let mut scripts = BTreeMap::new();
        scripts.insert(
            "latn".to_owned(),
            ScriptDesign {
                controls: vec!["H".into(), "O".into(), "n".into(), "o".into()],
                em_box: None,
                body_frame: None,
                zones,
                stems: BTreeMap::new(),
            },
        );

        DesignSystem {
            format_version: Some(FORMAT_VERSION.to_owned()),
            provenance: Some("authored".to_owned()),
            grid: Some(GridSpec {
                modulus: spec.grid.modulus,
                structure_step: spec.grid.structure_step,
                optical_step: spec.grid.optical_step,
                allow_off_grid_handles: spec.grid.allow_off_grid_handles,
            }),
            continuity_default: Some(spec.grid.continuity_default.clone()),
            scripts,
        }
    }

    /// Compact JSON summary exposed by `project_info` and `editor_context`.
    pub fn summary_json(self) -> serde_json::Value {
        let spec = self.spec();
        serde_json::json!({
            "id": spec.id,
            "name": spec.name,
            "upm": spec.upm,
            "structure_step": spec.grid.structure_step,
            "optical_step": spec.grid.optical_step,
            "modulus": spec.grid.modulus,
            "width_step": spec.grid.width_step,
            "editor_grid_spacing": spec.grid.editor_grid_spacing,
        })
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn detect_from_lilufo_path(path: &std::path::Path) -> Option<DesignStandard> {
    let design: DesignSystem = if path.is_dir() {
        let text = std::fs::read_to_string(path.join("design.json")).ok()?;
        serde_json::from_str(&text).ok()?
    } else {
        lilufo::load_path(path).ok()?.design?
    };
    let grid = design.grid?;
    if grid.structure_step == Some(8) && grid.optical_step == Some(2) {
        Some(DesignStandard::FontGarden)
    } else if grid.modulus == Some(1) && grid.structure_step.is_none() {
        Some(DesignStandard::GoogleFonts)
    } else {
        None
    }
}

impl fmt::Display for DesignStandard {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.id())
    }
}

impl FromStr for DesignStandard {
    type Err = String;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "font-garden" | "font_garden" | "fontgarden" | "font.garden" | "fgdn" | "1024" => {
                Ok(Self::FontGarden)
            }
            "google-fonts" | "google_fonts" | "googlefonts" | "gf" | "1000" => {
                Ok(Self::GoogleFonts)
            }
            other => Err(format!(
                "unknown design standard '{other}'; expected font-garden or google-fonts"
            )),
        }
    }
}

impl DesignStyle {
    /// All supported orthogonal design styles.
    pub const ALL: &'static [Self] = &[
        Self::Organic,
        Self::Geometric,
        Self::Chamfered,
        Self::Monoline,
    ];

    /// Canonical lowercase identifier.
    pub const fn id(self) -> &'static str {
        match self {
            Self::Organic => "organic",
            Self::Geometric => "geometric",
            Self::Chamfered => "chamfered",
            Self::Monoline => "monoline",
        }
    }
}

impl fmt::Display for DesignStyle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.id())
    }
}

impl FromStr for DesignStyle {
    type Err = String;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "organic" => Ok(Self::Organic),
            "geometric" => Ok(Self::Geometric),
            "chamfered" => Ok(Self::Chamfered),
            "monoline" => Ok(Self::Monoline),
            other => Err(format!(
                "unknown design style '{other}'; expected organic, geometric, chamfered, or monoline"
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use sha2::{Digest as _, Sha256};

    use super::*;

    #[test]
    fn standards_parse_format_and_decode_specs() {
        assert_eq!(DesignStandard::default(), DesignStandard::FontGarden);
        assert_eq!(
            "font-garden".parse::<DesignStandard>().unwrap(),
            DesignStandard::FontGarden
        );
        assert_eq!(
            "google-fonts".parse::<DesignStandard>().unwrap(),
            DesignStandard::GoogleFonts
        );
        assert!("unknown".parse::<DesignStandard>().is_err());

        let fg = DesignStandard::FontGarden.spec();
        assert_eq!(fg.id, "font-garden");
        assert_eq!(fg.upm, 1024);
        assert_eq!(fg.cap_height, 768);
        assert_eq!(fg.ascender, 768);
        assert_eq!(fg.x_height, 576);
        assert_eq!(fg.descender, -256);
        assert_eq!(fg.overshoot, 16);
        assert_eq!(fg.default_width, 640);
        assert_eq!(fg.space_width, 256);
        assert_eq!(fg.open_type_line_box.typo_ascender, 1024);
        assert_eq!(fg.open_type_line_box.typo_descender, -256);
        assert_eq!(fg.open_type_line_box.vendor_id.as_deref(), Some("FGDN"));
        assert_eq!(fg.grid.structure_step, Some(8));
        assert_eq!(fg.grid.optical_step, Some(2));
        assert_eq!(fg.grid.width_step, 8);
        assert_eq!(fg.grid.editor_grid_spacing, 2.0);
        assert_eq!(fg.grid.shift_nudge, 8.0);
        assert_eq!(fg.grid.command_nudge, 64.0);
        assert!(!fg.grid.allow_off_grid_handles);
        assert!(fg.prefer_lilufo_save);

        let gf = DesignStandard::GoogleFonts.spec();
        assert_eq!(gf.id, "google-fonts");
        assert_eq!(gf.upm, 1000);
        assert_eq!(gf.cap_height, 700);
        assert_eq!(gf.ascender, 800);
        assert_eq!(gf.x_height, 500);
        assert_eq!(gf.descender, -200);
        assert_eq!(gf.overshoot, 14);
        assert_eq!(gf.default_width, 600);
        assert_eq!(gf.space_width, 260);
        assert_eq!(gf.grid.modulus, Some(1));
        assert_eq!(gf.grid.width_step, 1);
        assert_eq!(gf.grid.editor_grid_spacing, 1.0);
        assert!(!gf.prefer_lilufo_save);
    }

    #[test]
    fn design_style_round_trips() {
        assert_eq!(DesignStyle::default(), DesignStyle::Organic);
        for style in DesignStyle::ALL {
            assert_eq!(style.to_string(), style.id());
            assert_eq!(style.id().parse::<DesignStyle>().unwrap(), *style);
        }
        assert!("invalid".parse::<DesignStyle>().is_err());
    }

    #[test]
    fn specimen_metric_calibration_snaps_to_standard_grid() {
        let fg_default = DesignStandard::FontGarden.calibrate_specimen_metrics(None, None, None);
        assert_eq!(
            fg_default,
            CalibratedStandardMetrics {
                upm: 1024.0,
                cap_height: 768.0,
                ascender: 768.0,
                x_height: 576.0,
                descender: -256.0,
            }
        );

        let fg_specimen = DesignStandard::FontGarden.calibrate_specimen_metrics(
            Some(92.6),
            Some(67.59),
            Some(25.0),
        );
        assert_eq!(fg_specimen.upm, 1024.0);
        assert_eq!(fg_specimen.cap_height, 768.0);
        assert_eq!(fg_specimen.x_height, 560.0);
        assert_eq!(fg_specimen.descender, -256.0);

        let fg_deep_desc = DesignStandard::FontGarden.calibrate_specimen_metrics(
            Some(100.0),
            Some(70.0),
            Some(40.0),
        );
        assert_eq!(fg_deep_desc.descender, -312.0);
        assert_eq!((fg_deep_desc.descender as i64).rem_euclid(8), 0);

        let gf_specimen = DesignStandard::GoogleFonts.calibrate_specimen_metrics(
            Some(92.6),
            Some(67.59),
            Some(30.0),
        );
        assert_eq!(gf_specimen.upm, 1000.0);
        assert_eq!(gf_specimen.cap_height, 700.0);
        assert_eq!(gf_specimen.ascender, 800.0);
        assert_eq!(gf_specimen.x_height, 511.0);
        assert_eq!(gf_specimen.descender, -200.0);
    }

    #[test]
    fn detect_for_project_reads_upm_and_lilufo_design_system() {
        let fg = Project::new_font_with_standard("fg.ufo".into(), DesignStandard::FontGarden);
        assert_eq!(
            DesignStandard::detect_for_project(&fg),
            DesignStandard::FontGarden
        );
        let gf = Project::new_font_with_standard("gf.ufo".into(), DesignStandard::GoogleFonts);
        assert_eq!(
            DesignStandard::detect_for_project(&gf),
            DesignStandard::GoogleFonts
        );
    }

    #[test]
    fn assets_and_docs_standards_v1_match_byte_for_byte_and_sha256() {
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .expect("repository root exists");
        let docs_dir = repo_root.join("docs/standards/v1");
        let index_text = std::fs::read_to_string(docs_dir.join("index.json"))
            .expect("docs/standards/v1/index.json exists");
        let index: serde_json::Value =
            serde_json::from_str(&index_text).expect("index.json parses");
        assert_eq!(index["schema_version"], 1);
        assert_eq!(index["generated_for"], "runebender-standards-v1");
        assert_eq!(index["base_url"], REMOTE_STANDARDS_BASE_URL);

        let entries = index["standards"].as_array().expect("standards array");
        assert_eq!(entries.len(), DesignStandard::ALL.len());

        for (standard, entry) in DesignStandard::ALL.iter().zip(entries.iter()) {
            let id = standard.id();
            assert_eq!(entry["id"], id);
            assert_eq!(entry["name"], standard.name());
            assert_eq!(entry["menu_title"], standard.menu_title());

            let asset_spec = repo_root.join(format!("assets/standards/{id}/standard.json"));
            let asset_md = repo_root.join(format!("assets/standards/{id}/standard.context.md"));
            let doc_spec = docs_dir.join(format!("{id}.json"));
            let doc_md = docs_dir.join(format!("{id}.context.md"));

            let asset_spec_bytes = std::fs::read(&asset_spec).expect("asset standard.json");
            let doc_spec_bytes = std::fs::read(&doc_spec).expect("docs standard json");
            assert_eq!(asset_spec_bytes, doc_spec_bytes, "{id} JSON drifted");
            assert_eq!(
                standard.spec_json().as_bytes(),
                doc_spec_bytes.as_slice(),
                "{id} compiled JSON drifted"
            );

            let asset_md_bytes = std::fs::read(&asset_md).expect("asset standard.context.md");
            let doc_md_bytes = std::fs::read(&doc_md).expect("docs standard markdown");
            assert_eq!(asset_md_bytes, doc_md_bytes, "{id} Markdown drifted");
            assert_eq!(
                standard.context_markdown().as_bytes(),
                doc_md_bytes.as_slice(),
                "{id} compiled Markdown drifted"
            );

            for (field, bytes, expected_path) in [
                ("spec", &doc_spec_bytes, format!("{id}.json")),
                ("markdown", &doc_md_bytes, format!("{id}.context.md")),
            ] {
                assert_eq!(entry[field]["path"], expected_path);
                assert_eq!(entry[field]["bytes"], bytes.len() as u64);
                let digest = Sha256::digest(bytes);
                let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
                assert_eq!(
                    entry[field]["sha256"], hex,
                    "SHA-256 mismatch for {expected_path}"
                );
            }
        }
    }
}
