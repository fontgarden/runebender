// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Google Fonts builder configuration as data.
//!
//! Opening a configuration validates and resolves its source paths.
//! Recipe definitions and other builder options are preserved without running them.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

const MAX_CONFIG_BYTES: usize = 256 * 1024;
const MAX_SOURCES: usize = 128;

/// Publication categories accepted by the Google Fonts builder.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum BuilderCategory {
    /// Display type.
    Display,
    /// Serif type.
    Serif,
    /// Sans-serif type.
    SansSerif,
    /// Handwriting type.
    Handwriting,
    /// Monospaced type.
    Monospace,
}

/// The commonly used gftools builder settings and the original additional settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildConfig {
    /// Source paths relative to the configuration file.
    pub sources: Vec<PathBuf>,
    /// Preferred order of registered or custom OpenType axes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub axis_order: Vec<String>,
    /// Optional family name override for the builder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub family_name: Option<String>,
    /// Whether to build variable fonts, defaulting to true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_variable: Option<bool>,
    /// Whether to build static fonts, defaulting to true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_static: Option<bool>,
    /// Whether to build static OpenType CFF fonts, defaulting to true.
    #[serde(rename = "buildOTF", default, skip_serializing_if = "Option::is_none")]
    pub build_otf: Option<bool>,
    /// Whether to build static TrueType fonts, defaulting to true.
    #[serde(rename = "buildTTF", default, skip_serializing_if = "Option::is_none")]
    pub build_ttf: Option<bool>,
    /// Whether to build webfonts, defaulting to the static setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_webfont: Option<bool>,
    /// STAT axis definitions, shared across the family or keyed by output filename.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stat: Option<serde_yaml_ng::Value>,
    /// Whether to autohint static TrueType fonts, defaulting to true.
    #[serde(
        rename = "autohintTTF",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub autohint_ttf: Option<bool>,
    /// Whether to request the builder's source-dependent postprocessing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_source_fixes: Option<bool>,
    /// Google Fonts publication categories.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<Vec<BuilderCategory>>,
    /// Other builder settings, retained through YAML serialization.
    #[serde(flatten)]
    pub additional: BTreeMap<String, serde_yaml_ng::Value>,
}

/// A family configuration and its validated, absolute source paths.
#[derive(Clone, Debug)]
pub struct FamilyBuild {
    /// The configuration file path.
    pub path: PathBuf,
    /// The parsed builder settings.
    pub config: BuildConfig,
    /// Validated sources in the order declared by the family.
    pub sources: Vec<PathBuf>,
}

impl BuildConfig {
    /// Parse a bounded gftools builder YAML file without loading any sources or recipes.
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > MAX_CONFIG_BYTES {
            return Err("builder config exceeds 256 KiB".into());
        }
        let config: Self = serde_yaml_ng::from_slice(bytes).map_err(|error| error.to_string())?;
        config.validate()?;
        Ok(config)
    }

    /// Serialize a validated builder config with its additional settings.
    pub fn to_yaml(&self) -> Result<String, String> {
        self.validate()?;
        let yaml = serde_yaml_ng::to_string(self).map_err(|error| error.to_string())?;
        if yaml.len() > MAX_CONFIG_BYTES {
            return Err("builder config exceeds 256 KiB".into());
        }
        Ok(yaml)
    }

    fn validate(&self) -> Result<(), String> {
        if self.sources.is_empty() || self.sources.len() > MAX_SOURCES {
            return Err(format!("builder config needs 1 to {MAX_SOURCES} sources"));
        }
        let mut sources = HashSet::new();
        for source in &self.sources {
            let relative = source.strip_prefix(".").unwrap_or(source);
            if relative.as_os_str().is_empty()
                || relative
                    .components()
                    .any(|component| !matches!(component, Component::Normal(_)))
                || relative.to_string_lossy().contains(['\\', ':'])
            {
                return Err(format!("unsafe builder source path {}", source.display()));
            }
            if !sources.insert(relative) {
                return Err(format!("duplicate builder source {}", source.display()));
            }
            if !relative.extension().is_some_and(|extension| {
                ["designspace", "ufo", "glyphs", "glyphspackage"]
                    .iter()
                    .any(|kind| extension.eq_ignore_ascii_case(kind))
            }) {
                return Err(format!(
                    "unsupported builder source format {}",
                    source.display()
                ));
            }
        }
        let mut tags = HashSet::new();
        for tag in &self.axis_order {
            if tag.len() != 4
                || !tag.bytes().all(|byte| byte.is_ascii_alphanumeric())
                || !tags.insert(tag)
            {
                return Err(format!("invalid or duplicate builder axis tag {tag:?}"));
            }
        }
        if self
            .family_name
            .as_ref()
            .is_some_and(|name| name.trim().is_empty() || name.chars().any(char::is_control))
        {
            return Err("builder familyName must be a nonempty label".into());
        }
        if let Some(categories) = &self.category
            && categories.iter().copied().collect::<HashSet<_>>().len() != categories.len()
        {
            return Err("builder category entries must be unique".into());
        }
        Ok(())
    }
}

impl FamilyBuild {
    /// Read a YAML path, a sources folder, or a family root containing sources/config.yaml.
    pub fn read(input: &Path) -> Result<Self, String> {
        let config = find_config(input)
            .ok_or_else(|| format!("no builder config at {}", input.display()))?;
        let parent = config
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let root = parent
            .canonicalize()
            .map_err(|error| format!("{}: {error}", parent.display()))?;
        let path = root.join(
            config
                .file_name()
                .ok_or("missing builder config filename")?,
        );
        let metadata =
            fs::symlink_metadata(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        if !metadata.is_file() {
            return Err(format!(
                "builder config must be a regular file: {}",
                path.display()
            ));
        }
        let file = fs::File::open(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        let mut bytes = Vec::new();
        file.take(MAX_CONFIG_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        let config =
            BuildConfig::parse(&bytes).map_err(|error| format!("{}: {error}", path.display()))?;
        let sources = config
            .sources
            .iter()
            .map(|source| resolve_source(&root, source))
            .collect::<Result<_, _>>()?;
        Ok(Self {
            path,
            config,
            sources,
        })
    }
}

/// Find a builder configuration without reading it or any source.
pub fn find_config(input: &Path) -> Option<PathBuf> {
    if input.extension().is_some_and(|extension| {
        extension.eq_ignore_ascii_case("yaml") || extension.eq_ignore_ascii_case("yml")
    }) {
        return Some(input.to_path_buf());
    }
    if !input.is_dir() {
        return None;
    }
    if input.extension().is_some_and(|extension| {
        [
            "ufo",
            "nufo",
            "glyphspackage",
            "fontra",
            "lilufo",
            "babelfont",
        ]
        .iter()
        .any(|kind| extension.eq_ignore_ascii_case(kind))
    }) {
        return None;
    }
    let sources = input.join("sources");
    let nested = fs::symlink_metadata(&sources).is_ok_and(|metadata| metadata.is_dir());
    [
        nested.then(|| sources.join("config.yaml")),
        Some(input.join("config.yaml")),
    ]
    .into_iter()
    .flatten()
    .find(|file| fs::symlink_metadata(file).is_ok())
}

fn resolve_source(root: &Path, relative: &Path) -> Result<PathBuf, String> {
    let mut path = root.to_path_buf();
    for segment in relative.components() {
        if segment == Component::CurDir {
            continue;
        }
        path.push(segment);
        let metadata =
            fs::symlink_metadata(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        if metadata.is_symlink() || !(metadata.is_file() || metadata.is_dir()) {
            return Err(format!("unsafe builder source entry {}", path.display()));
        }
    }
    let resolved = path
        .canonicalize()
        .map_err(|error| format!("{}: {error}", path.display()))?;
    if !resolved.starts_with(root) {
        return Err(format!(
            "builder source leaves the configuration directory: {}",
            relative.display()
        ));
    }
    Ok(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_a_google_fonts_builder_config() {
        let yaml = b"familyName: Core Family\nsources: [Core.designspace, italic/CoreItalic.glyphs]\naxisOrder: [wght, ital]\nbuildVariable: true\nbuildStatic: false\nbuildOTF: false\nbuildTTF: true\nbuildWebfont: true\nautohintTTF: false\nincludeSourceFixes: true\ncategory: [SANS_SERIF, DISPLAY]\nrecipeProvider: googlefonts\nstat:\n  wght: [400, 700]\n";
        let parsed = BuildConfig::parse(yaml).unwrap();
        assert_eq!(parsed.family_name.as_deref(), Some("Core Family"));
        assert_eq!(parsed.axis_order, ["wght", "ital"]);
        assert_eq!(parsed.build_otf, Some(false));
        assert_eq!(parsed.build_webfont, Some(true));
        assert_eq!(parsed.autohint_ttf, Some(false));
        assert_eq!(parsed.include_source_fixes, Some(true));
        assert_eq!(
            parsed.category.as_deref(),
            Some([BuilderCategory::SansSerif, BuilderCategory::Display].as_slice())
        );
        assert!(parsed.stat.is_some());
        assert_eq!(
            BuildConfig::parse(parsed.to_yaml().unwrap().as_bytes()).unwrap(),
            parsed
        );
    }

    #[test]
    fn refuses_paths_outside_the_configuration() {
        for source in [
            "../Outside.ufo",
            "/tmp/Outside.ufo",
            "x/../../Outside.ufo",
            "C:/Outside.ufo",
        ] {
            let yaml = format!("sources: ['{source}']");
            assert!(
                BuildConfig::parse(yaml.as_bytes())
                    .unwrap_err()
                    .contains("unsafe builder source")
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn refuses_symlinked_sources() {
        let scratch =
            crate::helper_process::TemporaryDirectory::new("runebender-builder-config").unwrap();
        let config = scratch.path().join("config.yaml");
        fs::write(&config, "sources: [Linked.ufo]\n").unwrap();
        let actual = scratch.path().join("Actual.ufo");
        fs::create_dir(&actual).unwrap();
        std::os::unix::fs::symlink(&actual, scratch.path().join("Linked.ufo")).unwrap();
        assert!(
            FamilyBuild::read(&config)
                .unwrap_err()
                .contains("unsafe builder source entry")
        );
    }
}
