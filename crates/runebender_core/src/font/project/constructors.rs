// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Project assembly around already canonical source documents.

use std::collections::{BTreeMap, HashSet};

use super::*;

impl Project {
    /// Build a new single-source document directly from typed canonical template values under the
    /// default [`crate::font::standard::DesignStandard::FontGarden`] standard.
    pub fn new_canonical_font(
        path: PathBuf,
        family: &str,
        style: &str,
        weight_class: u32,
    ) -> Result<Self, String> {
        Self::new_canonical_font_with_standard(
            path,
            family,
            style,
            weight_class,
            crate::font::standard::DesignStandard::default(),
        )
    }

    /// Build a new single-source document directly from typed canonical template values for
    /// `standard`.
    pub fn new_canonical_font_with_standard(
        path: PathBuf,
        family: &str,
        style: &str,
        weight_class: u32,
        standard: crate::font::standard::DesignStandard,
    ) -> Result<Self, String> {
        let specification = crate::font::new_font::specification_with_standard(
            family,
            style,
            weight_class,
            standard,
        )?;
        let variable = VariableData::from_new_font(specification)?;
        let mut project = Self::from_canonical_single_source(variable, path.clone(), true)?;
        project.export_source = Some(path);
        Ok(project)
    }

    /// Apply `standard` to an empty template document (one where no glyph has drawn contours or
    /// components across any source).
    ///
    /// Returns `Ok(true)` when metrics and placeholder widths were updated, or `Ok(false)` when
    /// at least one glyph already has drawn contours or components.
    pub fn apply_standard_to_empty_template(
        &mut self,
        standard: crate::font::standard::DesignStandard,
    ) -> Result<bool, String> {
        let sources: Vec<(SourceId, LayerId)> = self
            .document_sources()
            .map(|source| (source.id(), source.default_layer()))
            .collect();
        let glyph_names: Vec<String> = self.glyph_names().map(str::to_owned).collect();

        for (_, layer_id) in &sources {
            for name in &glyph_names {
                let Some(layer) = self.document_layer(name, layer_id) else {
                    continue;
                };
                if layer.contours().next().is_some() || layer.components().next().is_some() {
                    return Ok(false);
                }
            }
        }

        let spec = standard.spec();
        let target_default_width = f64::from(spec.default_width);
        let target_space_width = f64::from(spec.space_width);
        let known_default_widths: Vec<f64> = crate::font::standard::DesignStandard::ALL
            .iter()
            .map(|s| f64::from(s.spec().default_width))
            .collect();
        let known_space_widths: Vec<f64> = crate::font::standard::DesignStandard::ALL
            .iter()
            .map(|s| f64::from(s.spec().space_width))
            .collect();

        for (source_id, layer_id) in sources {
            self.edit_document_source_metadata(source_id, |draft| {
                let mut info = draft.font_info().clone();
                standard.apply_to_font_info(&mut info);
                draft.set_font_info(info);
                Ok(())
            })
            .map_err(|error| error.to_string())?;

            for name in &glyph_names {
                let Some(layer) = self.document_layer(name, &layer_id) else {
                    continue;
                };
                let current_width = layer.width();
                let target_width = if name == "space" {
                    if known_space_widths
                        .iter()
                        .any(|&w| (current_width - w).abs() < 1e-6)
                    {
                        Some(target_space_width)
                    } else {
                        None
                    }
                } else if known_default_widths
                    .iter()
                    .any(|&w| (current_width - w).abs() < 1e-6)
                {
                    Some(target_default_width)
                } else {
                    None
                };
                if let Some(new_width) = target_width
                    && (new_width - current_width).abs() >= 1e-6
                {
                    self.edit_document_layer(name, &layer_id, |draft| {
                        draft.set_width(new_width)?;
                        Ok(())
                    })
                    .map_err(|error| error.to_string())?;
                }
            }
        }

        Ok(true)
    }

    /// Finish an explicit UFO import boundary after its transient decoder has been validated.
    pub(in crate::font) fn from_ufo_boundary(
        path: PathBuf,
        font: &norad::Font,
    ) -> Result<Self, String> {
        let variable = super::super::persistence::ufo_codec::decode_source(font)
            .map_err(|error| error.to_string())?;
        Self::from_canonical_single_source(variable, path, false)
    }

    /// Finish an imported single-source document whose first save must create a new UFO.
    pub(crate) fn from_imported_ufo_boundary(
        path: PathBuf,
        font: &norad::Font,
    ) -> Result<Self, String> {
        let variable = super::super::persistence::ufo_codec::decode_source(font)
            .map_err(|error| error.to_string())?;
        Self::from_canonical_single_source(variable, path, true)
    }

    /// Decode imported Designspace sources into canonical ownership before projections exist.
    pub(crate) fn from_imported_designspace_boundary(
        document: norad::designspace::DesignSpaceDocument,
        sources: Vec<(String, norad::Font, PathBuf)>,
    ) -> Result<Self, String> {
        let mut source_map = BTreeMap::new();
        for (filename, font, path) in sources {
            if source_map.insert(filename.clone(), (font, path)).is_some() {
                return Err(format!("duplicate imported source {filename}"));
            }
        }
        let mut seen = HashSet::new();
        let filenames = document
            .sources
            .iter()
            .filter(|source| source.layer.is_none())
            .map(|source| {
                if !seen.insert(source.filename.clone()) {
                    return Err(format!(
                        "duplicate full source file {} is not editable independently",
                        source.filename
                    ));
                }
                if !source_map.contains_key(&source.filename) {
                    return Err(format!("missing imported source {}", source.filename));
                }
                Ok(source.filename.clone())
            })
            .collect::<Result<Vec<_>, String>>()?;
        if filenames.len() != source_map.len() {
            return Err("imported sources do not match Designspace sources".into());
        }
        let variable = super::super::persistence::ufo_codec::decode_sources(
            filenames
                .iter()
                .map(|filename| &source_map.get(filename).expect("checked source").0),
        )
        .map_err(|error| error.to_string())?;
        let mut inputs = BTreeMap::new();
        for filename in filenames {
            let (font, path) = source_map.remove(&filename).expect("checked source");
            let mut input = SourceInput::from_font(font, path);
            input.dirty = true;
            inputs.insert(filename, input);
        }
        Self::from_designspace_with_variable(
            document,
            |filename| {
                inputs
                    .remove(filename)
                    .ok_or("missing imported source".into())
            },
            Some(variable),
            None,
        )
        .map_err(String::from)
    }

    fn from_canonical_single_source(
        variable: VariableData,
        path: PathBuf,
        dirty: bool,
    ) -> Result<Self, String> {
        let source = SourceId(0);
        let name: Arc<str> = variable
            .font_info(source)
            .and_then(|info| info.names.style_name.clone())
            .unwrap_or_else(|| "Regular".into())
            .into();
        let mut project = Self::single_source(variable, SourceState::new(path, dirty), name);
        project.compute_compat();
        Ok(project)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "runebender-new-canonical-font-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn new_font_is_canonical_before_its_compatibility_projection() {
        let project = Project::new_canonical_font(
            PathBuf::from("CanonicalNew.ufo"),
            "Untitled",
            "Regular",
            400,
        )
        .unwrap();
        let source = project.source_id(0).unwrap();
        let layer = project.document_source(source).unwrap().default_layer();
        let names = project.glyph_names().collect::<Vec<_>>();
        assert_eq!(names.len(), 324);
        assert_eq!(names.first(), Some(&".notdef"));
        assert_eq!(project.document_source_is_modified(source), Some(true));
        assert_eq!(
            project.document_layer("space", &layer).unwrap().width(),
            256.0
        );
        assert_eq!(
            project
                .document_layer("space", &layer)
                .unwrap()
                .codepoints()
                .collect::<Vec<_>>(),
            [' ']
        );
        assert_eq!(project.document_layer("A", &layer).unwrap().width(), 640.0);
        assert_eq!(
            project
                .document_font_info(source)
                .unwrap()
                .names
                .family_name
                .as_deref(),
            Some("Untitled")
        );
        assert_eq!(
            project
                .document_font_info(source)
                .unwrap()
                .metrics
                .units_per_em,
            Some(1024.0)
        );
    }

    #[test]
    fn new_font_with_google_fonts_standard_uses_1000_upm_and_gf_widths() {
        let mut project = Project::new_font_with_standard(
            PathBuf::from("GoogleFontsNew.ufo"),
            crate::font::standard::DesignStandard::GoogleFonts,
        );
        let source = project.source_id(0).unwrap();
        let layer = project.document_source(source).unwrap().default_layer();
        assert_eq!(
            project.document_layer("space", &layer).unwrap().width(),
            260.0
        );
        assert_eq!(project.document_layer("A", &layer).unwrap().width(), 600.0);
        assert_eq!(
            project
                .document_font_info(source)
                .unwrap()
                .metrics
                .units_per_em,
            Some(1000.0)
        );
        assert!(
            project
                .apply_standard_to_empty_template(crate::font::standard::DesignStandard::FontGarden)
                .unwrap()
        );
        assert_eq!(
            project.document_layer("space", &layer).unwrap().width(),
            256.0
        );
        assert_eq!(project.document_layer("A", &layer).unwrap().width(), 640.0);
        assert_eq!(
            project
                .document_font_info(source)
                .unwrap()
                .metrics
                .units_per_em,
            Some(1024.0)
        );
    }

    #[test]
    fn new_font_save_and_reopen_preserve_the_template() {
        let scratch = Scratch::new();
        let path = scratch.0.join("CanonicalNew.ufo");
        let mut project = Project::new_font(path.clone());
        let names = project
            .glyph_names()
            .map(ToOwned::to_owned)
            .collect::<Vec<_>>();
        project.save().unwrap();
        let reopened = Project::load(&path).unwrap();
        let reopened_names = reopened.glyph_names().collect::<HashSet<_>>();
        assert_eq!(reopened_names.len(), names.len());
        assert!(
            names
                .iter()
                .all(|name| reopened_names.contains(name.as_str()))
        );
        let source = reopened.source_id(0).unwrap();
        let layer = reopened.document_source(source).unwrap().default_layer();
        assert_eq!(
            reopened.document_layer("space", &layer).unwrap().width(),
            256.0
        );
        assert_eq!(
            reopened
                .document_layer("A", &layer)
                .unwrap()
                .codepoints()
                .collect::<Vec<_>>(),
            ['A']
        );
    }

    #[test]
    fn binary_import_uses_canonical_construction_and_preserves_an_existing_destination() {
        let scratch = Scratch::new();
        let binary = scratch.0.join("Imported.ttf");
        std::fs::write(
            &binary,
            include_bytes!("../../../../../assets/fonts/VirtuaGrotesk-Regular.ttf"),
        )
        .unwrap();
        let occupied = scratch.0.join("Imported.ufo");
        std::fs::create_dir(&occupied).unwrap();
        std::fs::write(occupied.join("sentinel"), b"keep").unwrap();

        let project = Project::load(&binary).unwrap();
        let destination = scratch.0.join("Imported-import-1.ufo");
        let source = project.source_id(0).unwrap();

        assert_eq!(
            project.export_source.as_deref(),
            Some(destination.as_path())
        );
        assert_eq!(
            project.document_source_path(source),
            Some(destination.as_path())
        );
        assert_eq!(project.document_source_is_modified(source), Some(true));
        assert!(project.document_source(source).is_some());
        assert_eq!(std::fs::read(occupied.join("sentinel")).unwrap(), b"keep");
        assert!(!destination.exists());
    }

    #[test]
    fn imported_designspace_validates_canonical_sources_before_projection() {
        let document = crate::font::persistence::memory::designspace_from_str(
            r#"<designspace format="5.0">
  <axes><axis tag="wght" name="Weight" minimum="0" default="0" maximum="1"/></axes>
  <sources>
    <source filename="Regular.ufo" stylename="Regular"><location><dimension name="Weight" xvalue="0"/></location></source>
    <source filename="Bold.ufo" stylename="Bold"><location><dimension name="Weight" xvalue="1"/></location></source>
  </sources>
</designspace>"#,
        )
        .unwrap();
        let regular = imported_font("Regular", 500.0);
        let mut bold = imported_font("Bold", 700.0);
        bold.lib.insert(
            "public.skipExportGlyphs".into(),
            plist::Value::String("A".into()),
        );
        let inputs = |bold| {
            vec![
                (
                    "Regular.ufo".into(),
                    regular.clone(),
                    PathBuf::from("Import/Regular.ufo"),
                ),
                ("Bold.ufo".into(), bold, PathBuf::from("Import/Bold.ufo")),
            ]
        };

        let error =
            Project::from_imported_designspace_boundary(document.clone(), inputs(bold.clone()))
                .unwrap_err();
        assert!(error.contains("public.skipExportGlyphs"), "{error}");

        bold.lib.insert(
            "public.skipExportGlyphs".into(),
            plist::Value::Array(Vec::new()),
        );
        let project = Project::from_imported_designspace_boundary(document, inputs(bold)).unwrap();
        let bold_source = SourceId(1);
        let bold_layer = LayerId {
            source: bold_source,
            name: "public.default".into(),
        };
        assert_eq!(project.document_sources().count(), 2);
        assert!(
            project
                .document_sources()
                .all(|source| project.document_source_is_modified(source.id()) == Some(true))
        );
        assert_eq!(
            project.document_source_path(bold_source),
            Some(Path::new("Import/Bold.ufo"))
        );
        assert_eq!(
            project.document_layer("A", &bold_layer).unwrap().width(),
            700.0
        );
        assert!(project.document_designspace().is_some());
    }

    fn imported_font(style: &str, width: f64) -> norad::Font {
        let mut font = norad::Font::new();
        font.font_info.family_name = Some("Imported Family".into());
        font.font_info.style_name = Some(style.into());
        let mut glyph = norad::Glyph::new("A");
        glyph.width = width;
        glyph.codepoints.insert('A');
        font.default_layer_mut().insert_glyph(glyph);
        font
    }
}
