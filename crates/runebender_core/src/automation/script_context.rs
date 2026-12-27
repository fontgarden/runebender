// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Script detection and on-demand script context packs.
//!
//! Runebender ships a small set of offline script briefs compiled into the binary
//! and overlays fresher script packs from a local cache directory populated from
//! `https://runebender.org/context/v1/` when present.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use glyphs_reader::glyphdata::GlyphData;
use icu_properties::{CodePointMapData, CodePointMapDataBorrowed, props::Script};
use serde::{Deserialize, Serialize};

#[cfg(not(target_arch = "wasm32"))]
use super::context::MAX_FILE_BYTES;
use super::context::{ContextFile, Layer};
use crate::font::project::Project;

/// Base URL of the versioned remote script context registry on `runebender.org`.
pub const REMOTE_CONTEXT_BASE_URL: &str = "https://runebender.org/context/v1";

/// Environment variable overriding the local script-pack cache directory.
pub const SCRIPT_CACHE_ENV_VAR: &str = "RUNEBENDER_SCRIPT_CACHE_DIR";

/// Canonical lowercase script pack identifiers in deterministic precedence order.
pub const CANONICAL_SCRIPT_PACKS: &[&str] =
    &["latn", "latn-ext", "cyrl", "grek", "arab", "hebr", "deva"];

/// Supported script context packs shipped offline and hosted on `runebender.org`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ScriptPackId {
    /// Core Latin proportions, hero seeds, rhythm classes, and overshoots.
    Latn,
    /// European and Vietnamese Latin Extended traps and localization rules.
    LatnExt,
    /// Cyrillic upright, localized BGR/SRB, and cursive italic rules.
    Cyrl,
    /// Modern Monotonic Greek capital tonos and cursive lowercase ductus.
    Grek,
    /// Arabic joining-band weld, tooth rhythm, dotless skeletons, and `rlig`.
    Arab,
    /// Hebrew reversed horizontal-bar contrast and minimal-pair legibility gates.
    Hebr,
    /// Devanagari `shirorekha` headline weld, open-top exceptions, and conjuncts.
    Deva,
}

impl ScriptPackId {
    /// All canonical script packs in deterministic order.
    pub const ALL: &'static [Self] = &[
        Self::Latn,
        Self::LatnExt,
        Self::Cyrl,
        Self::Grek,
        Self::Arab,
        Self::Hebr,
        Self::Deva,
    ];

    /// Canonical lowercase pack tag.
    pub const fn tag(self) -> &'static str {
        match self {
            Self::Latn => "latn",
            Self::LatnExt => "latn-ext",
            Self::Cyrl => "cyrl",
            Self::Grek => "grek",
            Self::Arab => "arab",
            Self::Hebr => "hebr",
            Self::Deva => "deva",
        }
    }

    /// Parse a case-insensitive ISO 15924 tag or common script name.
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "latn" | "latin" => Ok(Self::Latn),
            "latn-ext" | "latin-ext" | "latin-extended" | "latn-euro" | "latn-viet" | "viet"
            | "vietnamese" => Ok(Self::LatnExt),
            "cyrl" | "cyrillic" => Ok(Self::Cyrl),
            "grek" | "greek" => Ok(Self::Grek),
            "arab" | "arabic" => Ok(Self::Arab),
            "hebr" | "hebrew" => Ok(Self::Hebr),
            "deva" | "devanagari" => Ok(Self::Deva),
            _ => Err(format!(
                "unknown script pack '{}'; expected 'auto' or one of: {}",
                raw.trim(),
                CANONICAL_SCRIPT_PACKS.join(", ")
            )),
        }
    }

    /// Compiled-in Tier-1 offline fallback brief for this script pack.
    pub const fn builtin_markdown(self) -> &'static str {
        match self {
            Self::Latn => include_str!("../../../../assets/context/scripts/latn.context.md"),
            Self::LatnExt => {
                include_str!("../../../../assets/context/scripts/latn-ext.context.md")
            }
            Self::Cyrl => include_str!("../../../../assets/context/scripts/cyrl.context.md"),
            Self::Grek => include_str!("../../../../assets/context/scripts/grek.context.md"),
            Self::Arab => include_str!("../../../../assets/context/scripts/arab.context.md"),
            Self::Hebr => include_str!("../../../../assets/context/scripts/hebr.context.md"),
            Self::Deva => include_str!("../../../../assets/context/scripts/deva.context.md"),
        }
    }
}

/// Look up the compiled-in offline Markdown brief for a script pack tag.
pub fn builtin_script_markdown(tag: &str) -> Option<&'static str> {
    ScriptPackId::parse(tag)
        .ok()
        .map(ScriptPackId::builtin_markdown)
}

/// Structured metadata describing how one script pack was resolved and where its
/// full remote Markdown and JSON recipes live on `runebender.org`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptPackDescriptor {
    /// Canonical lowercase script pack tag (`latn`, `latn-ext`, `cyrl`, ...).
    pub script: String,
    /// Resolution source: `"cached"` or `"builtin_offline"`.
    pub source: String,
    /// Full remote Markdown guidance URL on `runebender.org`.
    pub remote_markdown_url: String,
    /// Full remote structured JSON recipe URL on `runebender.org`.
    pub remote_recipe_url: String,
}

impl ScriptPackDescriptor {
    fn new(tag: &str, cached: bool) -> Self {
        Self {
            script: tag.to_owned(),
            source: if cached {
                "cached".to_owned()
            } else {
                "builtin_offline".to_owned()
            },
            remote_markdown_url: format!("{REMOTE_CONTEXT_BASE_URL}/scripts/{tag}.context.md"),
            remote_recipe_url: format!("{REMOTE_CONTEXT_BASE_URL}/scripts/{tag}.json"),
        }
    }
}

/// Resolve an explicit script argument (excluding `"auto"`), prepending `"latn"`
/// when `"latn-ext"` is requested.
pub fn resolve_explicit_scripts(explicit: &str) -> Result<Vec<&'static str>, String> {
    let pack = ScriptPackId::parse(explicit)?;
    match pack {
        ScriptPackId::LatnExt => Ok(vec![ScriptPackId::Latn.tag(), ScriptPackId::LatnExt.tag()]),
        other => Ok(vec![other.tag()]),
    }
}

/// Detect active script packs for `project`, or validate an explicit `script` override.
///
/// When `explicit` is `Some(tag)` and not `"auto"`, validates the tag and returns
/// its pack (plus `"latn"` ahead of `"latn-ext"`).
/// Otherwise inspects drawn glyphs in the active source first, falling back to all
/// present glyphs when no glyph has outlines or components yet.
/// Defaults to `["latn"]` when no script codepoints or names are present.
pub fn detect_project_scripts(
    project: &Project,
    explicit: Option<&str>,
) -> Result<Vec<&'static str>, String> {
    if let Some(raw) = explicit
        && !raw.trim().eq_ignore_ascii_case("auto")
    {
        return resolve_explicit_scripts(raw);
    }

    let Some(source_id) = project
        .source_id(project.active_source_index())
        .or_else(|| project.document_sources().next().map(|source| source.id()))
    else {
        return Ok(vec![ScriptPackId::Latn.tag()]);
    };
    let Some(source_view) = project.document_source(source_id) else {
        return Ok(vec![ScriptPackId::Latn.tag()]);
    };
    let default_layer = source_view.default_layer();

    let mut drawn_glyphs: Vec<(&str, Vec<u32>)> = Vec::new();
    let mut empty_glyphs: Vec<(&str, Vec<u32>)> = Vec::new();

    for name in project.glyph_names() {
        let Some(layer) = project.document_layer(name, &default_layer) else {
            continue;
        };
        let codepoints: Vec<u32> = layer.codepoints().map(u32::from).collect();
        let is_drawn = layer.contours().next().is_some() || layer.components().next().is_some();
        if is_drawn {
            drawn_glyphs.push((name, codepoints));
        } else {
            empty_glyphs.push((name, codepoints));
        }
    }

    if drawn_glyphs.is_empty() {
        return Ok(detect_scripts_from_glyphs(&empty_glyphs));
    }

    let mut detected = detect_scripts_flags(&drawn_glyphs);
    let empty_detected = detect_scripts_flags(&empty_glyphs);
    detected.cyrl |= empty_detected.cyrl;
    detected.grek |= empty_detected.grek;
    detected.arab |= empty_detected.arab;
    detected.hebr |= empty_detected.hebr;
    detected.deva |= empty_detected.deva;

    Ok(detected.into_tags())
}

#[derive(Default)]
struct DetectedScripts {
    latn: bool,
    latn_ext: bool,
    cyrl: bool,
    grek: bool,
    arab: bool,
    hebr: bool,
    deva: bool,
}

impl DetectedScripts {
    fn into_tags(mut self) -> Vec<&'static str> {
        if self.latn_ext {
            self.latn = true;
        }
        let mut out = Vec::new();
        if self.latn {
            out.push(ScriptPackId::Latn.tag());
        }
        if self.latn_ext {
            out.push(ScriptPackId::LatnExt.tag());
        }
        if self.cyrl {
            out.push(ScriptPackId::Cyrl.tag());
        }
        if self.grek {
            out.push(ScriptPackId::Grek.tag());
        }
        if self.arab {
            out.push(ScriptPackId::Arab.tag());
        }
        if self.hebr {
            out.push(ScriptPackId::Hebr.tag());
        }
        if self.deva {
            out.push(ScriptPackId::Deva.tag());
        }
        if out.is_empty() {
            out.push(ScriptPackId::Latn.tag());
        }
        out
    }

    fn record_codepoint(&mut self, cp: u32, scripts: CodePointMapDataBorrowed<'_, Script>) -> bool {
        let Some(ch) = char::from_u32(cp) else {
            return false;
        };
        match scripts.get(ch) {
            Script::Arabic => {
                self.arab = true;
                true
            }
            Script::Cyrillic => {
                self.cyrl = true;
                true
            }
            Script::Devanagari => {
                self.deva = true;
                true
            }
            Script::Greek => {
                self.grek = true;
                true
            }
            Script::Hebrew => {
                self.hebr = true;
                true
            }
            Script::Latin => {
                self.latn = true;
                if is_latin_extended_codepoint(cp) {
                    self.latn_ext = true;
                }
                true
            }
            _ => {
                if matches!(cp, 0x031B | 0x0326 | 0x0327 | 0x0328) {
                    self.latn = true;
                    self.latn_ext = true;
                    true
                } else {
                    false
                }
            }
        }
    }
}

fn is_latin_extended_codepoint(cp: u32) -> bool {
    matches!(
        cp,
        0x00C0..=0x00D6
            | 0x00D8..=0x00F6
            | 0x00F8..=0x024F
            | 0x1E00..=0x1EFF
            | 0x2C60..=0x2C7F
            | 0xA720..=0xA7FF
            | 0xAB30..=0xAB6F
    )
}

fn detect_scripts_flags(glyphs: &[(&str, Vec<u32>)]) -> DetectedScripts {
    let scripts = CodePointMapData::<Script>::new();
    let mut detected = DetectedScripts::default();

    for (name, codepoints) in glyphs {
        let mut matched_codepoint = false;
        for &cp in codepoints {
            if detected.record_codepoint(cp, scripts) {
                matched_codepoint = true;
            }
        }
        let matched_name = classify_glyph_name(name, &mut detected);
        if !matched_codepoint && !matched_name {
            classify_unencoded_glyph_via_glyphdata(name, scripts, &mut detected);
        }
    }

    detected
}

fn detect_scripts_from_glyphs(glyphs: &[(&str, Vec<u32>)]) -> Vec<&'static str> {
    detect_scripts_flags(glyphs).into_tags()
}

fn classify_glyph_name(name: &str, detected: &mut DetectedScripts) -> bool {
    let mut matched = false;

    for suffix in name.split('.').skip(1) {
        match suffix {
            "loclPLK" | "loclROM" | "loclMOL" | "loclTRK" | "loclAZE" | "loclCAT" | "loclNLD" => {
                detected.latn = true;
                detected.latn_ext = true;
                matched = true;
            }
            "loclBGR" | "loclSRB" | "loclMKD" => {
                detected.cyrl = true;
                matched = true;
            }
            "loclARA" | "loclFAR" | "loclURD" => {
                detected.arab = true;
                matched = true;
            }
            _ => {}
        }
    }

    let base = name.split('.').next().unwrap_or(name);
    for part in base.split('_') {
        if part.ends_with("-ar") {
            detected.arab = true;
            matched = true;
        } else if part.ends_with("-cy") {
            detected.cyrl = true;
            matched = true;
        } else if part.ends_with("-hb") {
            detected.hebr = true;
            matched = true;
        } else if part.ends_with("-deva") {
            detected.deva = true;
            matched = true;
        } else if part.ends_with("-grek") {
            detected.grek = true;
            matched = true;
        }
    }

    if is_latin_extended_trap_name(base) {
        detected.latn = true;
        detected.latn_ext = true;
        matched = true;
    }

    matched
}

fn is_latin_extended_trap_name(base: &str) -> bool {
    matches!(
        base,
        "lslash"
            | "Lslash"
            | "scommaaccent"
            | "Scommaaccent"
            | "tcommaaccent"
            | "Tcommaaccent"
            | "scedilla"
            | "Scedilla"
            | "tcedilla"
            | "Tcedilla"
            | "idotless"
            | "Idotaccent"
            | "Germandbls"
            | "germandbls"
            | "ohorn"
            | "Ohorn"
            | "uhorn"
            | "Uhorn"
            | "IJ"
            | "ij"
            | "ldot"
            | "Ldot"
            | "Aacute"
            | "aacute"
            | "Eacute"
            | "eacute"
            | "Oacute"
            | "oacute"
            | "Sacute"
            | "sacute"
            | "Cacute"
            | "cacute"
            | "Nacute"
            | "nacute"
            | "Zacute"
            | "zacute"
            | "acircumflexacute"
            | "ecircumflexdotbelow"
            | "ohornacute"
            | "uhorntilde"
            | "horncomb"
            | "commabelowcomb"
    )
}

fn glyph_data() -> &'static GlyphData {
    static GLYPH_DATA: OnceLock<GlyphData> = OnceLock::new();
    GLYPH_DATA.get_or_init(GlyphData::default)
}

fn classify_unencoded_glyph_via_glyphdata(
    name: &str,
    scripts: CodePointMapDataBorrowed<'_, Script>,
    detected: &mut DetectedScripts,
) {
    let base = name.split('.').next().unwrap_or(name);
    if base.is_empty() || base.starts_with('.') {
        return;
    }
    let data = glyph_data();
    for part in base.split('_') {
        if let Some(cp) = data.query(part, None).and_then(|info| info.codepoint) {
            detected.record_codepoint(cp, scripts);
        }
    }
}

/// Resolve the default local cache directory for `runebender.org/context/v1/scripts`.
///
/// Honors `RUNEBENDER_SCRIPT_CACHE_DIR` when set, otherwise falls back to
/// `$XDG_CACHE_HOME/runebender/context/v1/scripts`, macOS
/// `~/Library/Caches/runebender/context/v1/scripts`, or Linux
/// `~/.cache/runebender/context/v1/scripts`.
pub fn default_script_cache_dir() -> Option<PathBuf> {
    #[cfg(target_arch = "wasm32")]
    {
        None
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        if let Some(override_dir) = std::env::var_os(SCRIPT_CACHE_ENV_VAR)
            && !override_dir.is_empty()
        {
            return Some(PathBuf::from(override_dir));
        }
        if let Some(xdg_cache) = std::env::var_os("XDG_CACHE_HOME")
            && !xdg_cache.is_empty()
        {
            return Some(
                PathBuf::from(xdg_cache)
                    .join("runebender")
                    .join("context")
                    .join("v1")
                    .join("scripts"),
            );
        }
        #[cfg(target_os = "macos")]
        {
            std::env::var_os("HOME").map(|home| {
                PathBuf::from(home)
                    .join("Library")
                    .join("Caches")
                    .join("runebender")
                    .join("context")
                    .join("v1")
                    .join("scripts")
            })
        }
        #[cfg(target_os = "windows")]
        {
            std::env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .or_else(|| {
                    std::env::var_os("HOME")
                        .map(|home| PathBuf::from(home).join("AppData").join("Local"))
                })
                .map(|root| {
                    root.join("runebender")
                        .join("context")
                        .join("v1")
                        .join("scripts")
                })
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            std::env::var_os("HOME").map(|home| {
                PathBuf::from(home)
                    .join(".cache")
                    .join("runebender")
                    .join("context")
                    .join("v1")
                    .join("scripts")
            })
        }
    }
}

/// Read a bounded regular non-symlink cache file.
#[cfg(not(target_arch = "wasm32"))]
fn read_cached_file(path: &Path) -> Option<String> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > MAX_FILE_BYTES {
        return None;
    }
    use std::io::Read as _;
    let mut text = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAX_FILE_BYTES)
        .read_to_string(&mut text)
        .ok()?;
    Some(text)
}

#[cfg(target_arch = "wasm32")]
fn read_cached_file(_path: &Path) -> Option<String> {
    None
}

/// Load `Layer::Script` files and descriptors for the requested script pack tags.
///
/// For each tag, reads `<cache_dir>/<tag>.context.md` (and optional `<tag>.json`)
/// when present as regular, non-symlink files within `MAX_FILE_BYTES`, falling
/// back to the compiled-in offline Markdown brief otherwise.
pub fn load_script_packs(
    scripts: &[&str],
    cache_dir: Option<&Path>,
) -> (Vec<ContextFile>, Vec<ScriptPackDescriptor>) {
    let mut files = Vec::new();
    let mut descriptors = Vec::new();
    let mut seen: Vec<ScriptPackId> = Vec::new();

    for raw in scripts {
        let Ok(pack) = ScriptPackId::parse(raw) else {
            continue;
        };
        if seen.contains(&pack) {
            continue;
        }
        seen.push(pack);

        let tag = pack.tag();
        let md_path = cache_dir.map(|dir| dir.join(format!("{tag}.context.md")));
        let json_path = cache_dir.map(|dir| dir.join(format!("{tag}.json")));

        let cached_md = md_path.as_deref().and_then(read_cached_file);
        let cached_json = json_path.as_deref().and_then(read_cached_file);
        let is_cached = cached_md.is_some() || cached_json.is_some();

        match (cached_md, md_path) {
            (Some(text), Some(path)) => {
                files.push(ContextFile {
                    layer: Layer::Script,
                    name: tag.to_owned(),
                    path: Some(path),
                    text,
                });
            }
            _ => {
                files.push(ContextFile {
                    layer: Layer::Script,
                    name: tag.to_owned(),
                    path: None,
                    text: pack.builtin_markdown().to_owned(),
                });
            }
        }

        if let (Some(text), Some(path)) = (cached_json, json_path) {
            files.push(ContextFile {
                layer: Layer::Script,
                name: format!("{tag}.json"),
                path: Some(path),
                text,
            });
        }

        descriptors.push(ScriptPackDescriptor::new(tag, is_cached));
    }

    (files, descriptors)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest as _, Sha256};

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "runebender-script-context-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn draw_square(project: &mut Project, glyph: &str) {
        let source = project.source_id(0).unwrap();
        let layer = project.document_source(source).unwrap().default_layer();
        project
            .edit_document_layer(glyph, &layer, |draft| {
                let (contour, _) = draft.start_contour(kurbo::Point::new(0.0, 0.0))?;
                draft.append_contour_segment(
                    contour,
                    None,
                    kurbo::Point::new(200.0, 0.0),
                    false,
                )?;
                draft.append_contour_segment(
                    contour,
                    None,
                    kurbo::Point::new(200.0, 500.0),
                    false,
                )?;
                draft.append_contour_segment(
                    contour,
                    None,
                    kurbo::Point::new(0.0, 500.0),
                    false,
                )?;
                draft.close_contour(contour, None)?;
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn explicit_script_tags_normalize_and_reject_unknown() {
        let project = Project::new_font("never-saved.ufo".into());
        assert_eq!(
            detect_project_scripts(&project, Some("Latin")).unwrap(),
            ["latn"]
        );
        assert_eq!(
            detect_project_scripts(&project, Some("latn-ext")).unwrap(),
            ["latn", "latn-ext"]
        );
        assert_eq!(
            detect_project_scripts(&project, Some("Cyrillic")).unwrap(),
            ["cyrl"]
        );
        assert_eq!(
            detect_project_scripts(&project, Some("GREK")).unwrap(),
            ["grek"]
        );
        assert_eq!(
            detect_project_scripts(&project, Some("arabic")).unwrap(),
            ["arab"]
        );
        assert_eq!(
            detect_project_scripts(&project, Some("HEBR")).unwrap(),
            ["hebr"]
        );
        assert_eq!(
            detect_project_scripts(&project, Some("Devanagari")).unwrap(),
            ["deva"]
        );
        let err = detect_project_scripts(&project, Some("klingon")).unwrap_err();
        assert!(err.contains("unknown script pack"));
    }

    #[test]
    fn fresh_gf_latin_core_template_detects_latn_and_latn_ext() {
        let project = Project::new_font("never-saved.ufo".into());
        assert_eq!(
            detect_project_scripts(&project, None).unwrap(),
            ["latn", "latn-ext"]
        );
        assert_eq!(
            detect_project_scripts(&project, Some("auto")).unwrap(),
            ["latn", "latn-ext"]
        );
    }

    #[test]
    fn drawn_glyphs_take_priority_over_empty_template_glyphs() {
        let mut project = Project::new_font("never-saved.ufo".into());
        draw_square(&mut project, "H");
        draw_square(&mut project, "O");
        // Drawn Basic Latin only -> only ["latn"], even though empty template has Latin Extended.
        assert_eq!(detect_project_scripts(&project, None).unwrap(), ["latn"]);

        // Now test a font with drawn Cyrillic only.
        let mut cyrl = Project::new_font("cyrl-only.ufo".into());
        cyrl.add_document_glyph("En-cy", 600.0, Some('\u{041D}' as u32))
            .unwrap();
        cyrl.add_document_glyph("Ii-cy", 600.0, Some('\u{0418}' as u32))
            .unwrap();
        draw_square(&mut cyrl, "En-cy");
        draw_square(&mut cyrl, "Ii-cy");
        assert_eq!(detect_project_scripts(&cyrl, None).unwrap(), ["cyrl"]);
    }

    #[test]
    fn empty_slots_for_additional_scripts_are_detected_alongside_drawn_latin() {
        let mut project = Project::new_font("multi-script.ufo".into());
        draw_square(&mut project, "H");
        draw_square(&mut project, "O");
        project
            .add_document_glyph("En-cy", 600.0, Some('\u{041D}' as u32))
            .unwrap();
        project
            .add_document_glyph("Alpha-grek", 600.0, Some('\u{0391}' as u32))
            .unwrap();
        project
            .add_document_glyph("beh-ar", 400.0, Some('\u{0628}' as u32))
            .unwrap();
        assert_eq!(
            detect_project_scripts(&project, None).unwrap(),
            ["latn", "cyrl", "grek", "arab"]
        );
    }

    #[test]
    fn detects_suffix_scripts_and_non_latin_ranges() {
        let mut arab = Project::new_font("arab.ufo".into());
        arab.add_document_glyph("behDotless-ar.init", 400.0, None)
            .unwrap();
        draw_square(&mut arab, "behDotless-ar.init");
        assert_eq!(detect_project_scripts(&arab, None).unwrap(), ["arab"]);

        let mut hebr = Project::new_font("hebr.ufo".into());
        hebr.add_document_glyph("bet-hb", 500.0, Some('\u{05D1}' as u32))
            .unwrap();
        draw_square(&mut hebr, "bet-hb");
        assert_eq!(detect_project_scripts(&hebr, None).unwrap(), ["hebr"]);

        let mut deva = Project::new_font("deva.ufo".into());
        deva.add_document_glyph("ka-deva", 600.0, Some('\u{0915}' as u32))
            .unwrap();
        draw_square(&mut deva, "ka-deva");
        assert_eq!(detect_project_scripts(&deva, None).unwrap(), ["deva"]);

        let mut grek = Project::new_font("grek.ufo".into());
        grek.add_document_glyph("Alphatonos", 600.0, None).unwrap();
        draw_square(&mut grek, "Alphatonos");
        assert_eq!(detect_project_scripts(&grek, None).unwrap(), ["grek"]);
    }

    #[test]
    fn empty_scriptless_glyphs_default_to_latn() {
        let glyphs: Vec<(&str, Vec<u32>)> = vec![(".notdef", vec![]), ("space", vec![0x20])];
        assert_eq!(detect_scripts_from_glyphs(&glyphs), ["latn"]);
    }

    #[test]
    fn cache_overlay_loads_markdown_and_json_and_rejects_oversize_or_symlink() {
        let cache = scratch("overlay");
        std::fs::write(cache.join("cyrl.context.md"), "# Cached Cyrillic").unwrap();
        std::fs::write(cache.join("cyrl.json"), r#"{"script":"cyrl"}"#).unwrap();

        let (files, descriptors) = load_script_packs(&["cyrl", "hebr"], Some(&cache));
        assert_eq!(files.len(), 3);
        assert_eq!(files[0].layer, Layer::Script);
        assert_eq!(files[0].name, "cyrl");
        assert_eq!(files[0].text, "# Cached Cyrillic");
        assert_eq!(files[0].path, Some(cache.join("cyrl.context.md")));
        assert_eq!(files[1].name, "cyrl.json");
        assert_eq!(files[1].text, r#"{"script":"cyrl"}"#);
        assert_eq!(files[2].name, "hebr");
        assert!(files[2].path.is_none());
        assert!(files[2].text.contains("Hebrew"));

        assert_eq!(descriptors[0].script, "cyrl");
        assert_eq!(descriptors[0].source, "cached");
        assert_eq!(
            descriptors[0].remote_markdown_url,
            "https://runebender.org/context/v1/scripts/cyrl.context.md"
        );
        assert_eq!(
            descriptors[0].remote_recipe_url,
            "https://runebender.org/context/v1/scripts/cyrl.json"
        );
        assert_eq!(descriptors[1].script, "hebr");
        assert_eq!(descriptors[1].source, "builtin_offline");

        // Oversize cache file falls back to compiled-in offline brief.
        let oversized = "x".repeat(MAX_FILE_BYTES as usize + 32);
        std::fs::write(cache.join("arab.context.md"), oversized).unwrap();
        let (arab_files, arab_desc) = load_script_packs(&["arab"], Some(&cache));
        assert_eq!(arab_files.len(), 1);
        assert!(arab_files[0].path.is_none());
        assert_eq!(arab_desc[0].source, "builtin_offline");

        #[cfg(unix)]
        {
            let target = cache.join("real.txt");
            std::fs::write(&target, "symlink target").unwrap();
            std::os::unix::fs::symlink(&target, cache.join("grek.context.md")).unwrap();
            let (grek_files, grek_desc) = load_script_packs(&["grek"], Some(&cache));
            assert_eq!(grek_files.len(), 1);
            assert!(grek_files[0].path.is_none());
            assert_eq!(grek_desc[0].source, "builtin_offline");
        }

        let _ = std::fs::remove_dir_all(cache);
    }

    #[test]
    fn registry_index_matches_all_docs_context_v1_files_and_sha256() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../docs/context/v1")
            .canonicalize()
            .expect("docs/context/v1 directory exists");
        let index_text = std::fs::read_to_string(root.join("index.json"))
            .expect("docs/context/v1/index.json exists");
        let index: serde_json::Value =
            serde_json::from_str(&index_text).expect("index.json is valid JSON");

        assert_eq!(index["version"], "1.0.0");
        assert_eq!(index["generated_for"], "runebender-context-v1");
        assert_eq!(index["base_url"], REMOTE_CONTEXT_BASE_URL);

        let packs = index["packs"].as_array().expect("packs is an array");
        assert_eq!(packs.len(), CANONICAL_SCRIPT_PACKS.len());

        let required_recipe_keys = [
            "script",
            "display_name",
            "hero_seed_glyphs",
            "nano_banana_strip_recipes",
            "metric_zones",
            "contrast_model",
            "spacing_classes",
            "anchor_zones",
            "opentype_fea_templates",
            "false_friends_checklist",
            "shaping_proof_words",
        ];

        for (pack, expected_tag) in packs.iter().zip(CANONICAL_SCRIPT_PACKS.iter()) {
            assert_eq!(pack["script"], *expected_tag);

            for (kind, expect_json) in [("markdown", false), ("recipe", true)] {
                let entry = &pack[kind];
                let rel_path = entry["path"].as_str().expect("path string");
                let declared_bytes = entry["bytes"].as_u64().expect("bytes u64");
                let declared_sha = entry["sha256"].as_str().expect("sha256 hex string");

                let full_path = root.join(rel_path);
                let bytes = std::fs::read(&full_path)
                    .unwrap_or_else(|e| panic!("failed to read {}: {e}", full_path.display()));
                assert_eq!(
                    bytes.len() as u64,
                    declared_bytes,
                    "byte size mismatch for {rel_path}"
                );

                let digest = Sha256::digest(&bytes);
                let actual_sha: String = digest.iter().map(|b| format!("{b:02x}")).collect();
                assert_eq!(
                    actual_sha, declared_sha,
                    "SHA-256 mismatch for {rel_path}; regenerate docs/context/v1/index.json"
                );

                let text = std::str::from_utf8(&bytes)
                    .unwrap_or_else(|e| panic!("{rel_path} is not valid UTF-8: {e}"));
                assert!(!text.trim().is_empty(), "{rel_path} must not be empty");

                if expect_json {
                    let parsed: serde_json::Value = serde_json::from_str(text)
                        .unwrap_or_else(|e| panic!("{rel_path} is not valid JSON: {e}"));
                    for key in required_recipe_keys {
                        assert!(
                            parsed.get(key).is_some(),
                            "{rel_path} is missing required key '{key}'"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn builtin_script_markdown_matches_docs_context_v1_byte_for_byte() {
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .expect("repository root exists");
        let index_text = std::fs::read_to_string(repo_root.join("docs/context/v1/index.json"))
            .expect("docs/context/v1/index.json exists");
        let index: serde_json::Value =
            serde_json::from_str(&index_text).expect("index.json is valid JSON");
        let packs = index["packs"].as_array().expect("packs is an array");

        for pack in ScriptPackId::ALL {
            let tag = pack.tag();
            let assets_path = repo_root.join(format!("assets/context/scripts/{tag}.context.md"));
            let docs_path = repo_root.join(format!("docs/context/v1/scripts/{tag}.context.md"));
            let assets_bytes = std::fs::read(&assets_path)
                .unwrap_or_else(|e| panic!("failed to read {}: {e}", assets_path.display()));
            let docs_bytes = std::fs::read(&docs_path)
                .unwrap_or_else(|e| panic!("failed to read {}: {e}", docs_path.display()));

            assert_eq!(
                assets_bytes, docs_bytes,
                "assets/context/scripts/{tag}.context.md drifted from docs/context/v1/scripts/{tag}.context.md"
            );
            assert_eq!(
                pack.builtin_markdown().as_bytes(),
                docs_bytes.as_slice(),
                "compiled-in {tag} markdown drifted from docs/context/v1/scripts/{tag}.context.md"
            );

            let declared_sha = packs
                .iter()
                .find(|entry| entry["script"] == tag)
                .and_then(|entry| entry["markdown"]["sha256"].as_str())
                .unwrap_or_else(|| panic!("missing index.json entry for {tag}"));
            let digest = Sha256::digest(&assets_bytes);
            let actual_sha: String = digest.iter().map(|b| format!("{b:02x}")).collect();
            assert_eq!(
                actual_sha, declared_sha,
                "assets/context/scripts/{tag}.context.md SHA-256 mismatch against docs/context/v1/index.json"
            );
        }
    }
}
