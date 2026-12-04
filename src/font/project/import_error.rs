// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Validation errors at the transient UFO-to-document boundary.

use std::path::PathBuf;
use std::{error::Error, fmt};

use crate::font::canonical_metadata::CanonicalMetadataError;
use crate::font::model::font_info::CanonicalFontInfoError;
use crate::font::model::glyph_metadata::GlyphMetadataError;

/// Failure to open or publish the source files of a project.
#[derive(Debug)]
#[non_exhaustive]
pub enum SourceError {
    /// An operating-system error occurred while accessing a source path.
    Io {
        /// Filesystem path involved in this operation.
        path: PathBuf,
        /// The underlying operating-system error.
        source: std::io::Error,
    },
    /// Reading or converting the selected source failed.
    Open {
        /// User-selected source path.
        path: PathBuf,
        /// Explanation from the file-format adapter.
        reason: String,
    },
    /// Assembling a decoded Designspace and its UFOs failed.
    Designspace {
        /// User-selected Designspace path.
        path: PathBuf,
        /// Assembly failure.
        source: DesignspaceOpenError,
    },
    /// Publication of an open project failed.
    Save(String),
    /// Publication to a new directory failed.
    SaveAs(String),
}

impl fmt::Display for SourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => write!(f, "{}: {source}", path.display()),
            Self::Designspace { source, .. } => source.fmt(f),
            Self::Open { reason, .. } | Self::Save(reason) | Self::SaveAs(reason) => {
                f.write_str(reason)
            }
        }
    }
}

impl Error for SourceError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::Designspace { source, .. } => Some(source),
            _ => None,
        }
    }
}

impl SourceError {
    pub(crate) fn io(path: &std::path::Path, source: std::io::Error) -> Self {
        Self::Io {
            path: path.to_owned(),
            source,
        }
    }

    pub(crate) fn open(path: &std::path::Path, reason: String) -> Self {
        Self::Open {
            path: path.to_owned(),
            reason,
        }
    }
}

impl From<SourceError> for String {
    fn from(error: SourceError) -> Self {
        error.to_string()
    }
}

/// Why decoded source data could not become a canonical project.
#[derive(Debug)]
#[non_exhaustive]
pub enum ProjectImportError {
    /// No source was supplied for canonical construction.
    MissingSource,
    /// Kerning or group metadata is invalid.
    FontMetadata(CanonicalMetadataError),
    /// Font information violates a canonical invariant.
    FontInfo(CanonicalFontInfoError),
    /// A glyph's standardized metadata is invalid.
    GlyphMetadata {
        /// Glyph whose metadata failed validation.
        glyph: String,
        /// The metadata validation failure.
        source: GlyphMetadataError,
    },
}

impl fmt::Display for ProjectImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingSource => f.write_str("canonical import needs at least one UFO source"),
            Self::FontMetadata(error) => error.fmt(f),
            Self::FontInfo(error) => error.fmt(f),
            Self::GlyphMetadata { glyph, source } => write!(f, "glyph {glyph}: {source}"),
        }
    }
}

impl Error for ProjectImportError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::MissingSource => None,
            Self::FontMetadata(error) => Some(error),
            Self::FontInfo(error) => Some(error),
            Self::GlyphMetadata { source, .. } => Some(source),
        }
    }
}

/// Why a Designspace and its UFO sources could not be assembled into a project.
#[derive(Debug)]
#[non_exhaustive]
pub enum DesignspaceOpenError {
    /// The editor cannot preview cross-axis mappings.
    CrossAxisMappings,
    /// Two axes use the same name or tag.
    DuplicateAxis,
    /// The selected axis is discrete.
    DiscreteAxis(String),
    /// An axis declaration is invalid.
    InvalidAxis(String),
    /// A source or instance location is invalid.
    InvalidLocation(String),
    /// A full source file is used at more than one location.
    DuplicateFullSource(String),
    /// Two full sources occupy the same location.
    DuplicateLocation,
    /// The Designspace declares no full sources.
    MissingFullSource,
    /// No full source is at the mapped default.
    MissingDefault,
    /// A sparse source has no full source in its UFO.
    MissingLayerSource(String),
    /// The UFO does not contain the declared sparse source layer.
    MissingLayer {
        /// Source filename declared by the Designspace.
        filename: String,
        /// UFO layer name declared by the Designspace.
        layer: String,
    },
    /// A source loader supplied by the host could not read a UFO.
    LoadSource {
        /// Source filename requested from the host.
        filename: String,
        /// Diagnostic reported by the host.
        reason: String,
    },
    /// A decoded UFO failed canonical validation.
    InvalidSource(ProjectImportError),
    /// Internal source identities did not match the Designspace's full sources.
    SourceCountMismatch,
    /// Designspace metadata failed canonical validation.
    InvalidDesignspace(String),
    /// The sources could not form a variation model.
    InvalidVariationModel(String),
}

impl fmt::Display for DesignspaceOpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CrossAxisMappings => {
                f.write_str("cross-axis mappings are not supported by the preview model")
            }
            Self::DuplicateAxis => f.write_str("designspace axes must have unique names and tags"),
            Self::DiscreteAxis(name) => write!(f, "{name}: discrete axes are not yet supported"),
            Self::InvalidAxis(reason)
            | Self::InvalidLocation(reason)
            | Self::InvalidDesignspace(reason)
            | Self::InvalidVariationModel(reason)
            | Self::LoadSource { reason, .. } => f.write_str(reason),
            Self::DuplicateFullSource(filename) => write!(
                f,
                "duplicate full source file {filename} is not editable independently"
            ),
            Self::DuplicateLocation => f.write_str("duplicate full source locations are ambiguous"),
            Self::MissingFullSource => f.write_str("designspace has no full sources"),
            Self::MissingDefault => {
                f.write_str("designspace has no source at the mapped default location")
            }
            Self::MissingLayerSource(filename) => {
                write!(
                    f,
                    "layer source {filename} requires a full source from the same UFO"
                )
            }
            Self::MissingLayer { filename, layer } => {
                write!(f, "{filename}: missing source layer {layer}")
            }
            Self::InvalidSource(error) => error.fmt(f),
            Self::SourceCountMismatch => {
                f.write_str("canonical source count does not match Designspace sources")
            }
        }
    }
}

impl Error for DesignspaceOpenError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::InvalidSource(error) => Some(error),
            _ => None,
        }
    }
}

impl From<DesignspaceOpenError> for String {
    fn from(error: DesignspaceOpenError) -> Self {
        error.to_string()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::font::persistence::memory::{open_memory_project, ufo_files_from_font};
    use crate::font::project::{Project, SourceInput};

    fn malformed_font() -> norad::Font {
        let mut font = norad::Font::new();
        font.default_layer_mut()
            .insert_glyph(norad::Glyph::new("a"));
        font.lib
            .insert("public.skipExportGlyphs".into(), "not-an-array".into());
        font
    }

    #[test]
    fn decoded_source_exposes_the_typed_validation_cause() {
        let error = Project::from_source(SourceInput::from_font(
            malformed_font(),
            PathBuf::from("Malformed.ufo"),
        ))
        .unwrap_err();
        assert!(matches!(
            &error,
            ProjectImportError::GlyphMetadata { glyph, .. } if glyph == "a"
        ));
        assert!(
            error
                .source()
                .unwrap()
                .downcast_ref::<GlyphMetadataError>()
                .is_some()
        );
    }

    struct Scratch(PathBuf);

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn malformed_metadata_is_an_error_for_disk_and_memory_imports() {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let scratch = Scratch(std::env::temp_dir().join(format!(
            "runebender-invalid-source-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        )));
        std::fs::create_dir(&scratch.0).unwrap();
        let ufo = scratch.0.join("Malformed.ufo");
        let font = malformed_font();
        font.save(&ufo).unwrap();
        assert!(Project::load(&ufo).is_err());

        let designspace = scratch.0.join("Malformed.designspace");
        std::fs::write(
            &designspace,
            r#"<?xml version="1.0" encoding="UTF-8"?>
<designspace format="5.0"><sources><source filename="Malformed.ufo" name="Regular"><location/></source></sources></designspace>"#,
        )
        .unwrap();
        assert!(Project::load(&designspace).is_err());

        let encoded = ufo_files_from_font(&font, &HashMap::new(), &HashMap::new()).unwrap();
        assert!(open_memory_project(Some("Malformed.ufo"), &encoded.files).is_err());
        let folder_files = encoded
            .files
            .into_iter()
            .map(|(name, bytes)| (format!("Malformed.ufo/{name}"), bytes))
            .collect::<Vec<_>>();
        assert!(open_memory_project(None, &folder_files).is_err());
    }
}
