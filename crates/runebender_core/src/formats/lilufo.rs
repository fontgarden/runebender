// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Adapter for `lilufo` font sources (`.lilufo/` directories, `.lilufo.json`, and `.lilufo.jsonl`).
//!
//! Opening a `lilufo` source lowers it through the reference `lilufo` crate into a `DesignSpace` 5
//! and UFO 3 working copy inside Runebender's managed cache directory so live editing, axis
//! scrubbing, Designspace Map inspection, and `fontc` preview compilation work immediately.

use std::path::Path;

use super::glyphs_import::{ConversionResult, ConvertedFile};

/// Convert a `.lilufo/` directory, `.lilufo.json`, or `.lilufo.jsonl` source to UFO files
/// and, when it defines axes or multiple masters, a `DesignSpace` 5 document.
pub fn to_ufo_files(path: &Path) -> Result<ConversionResult, String> {
    let doc = lilufo::load_path(path)?;
    let family_name = doc.font.family_name.primary().to_owned();
    let has_axes = doc.axes.as_ref().is_some_and(|axes| !axes.axes.is_empty());

    let temporary = crate::helper_process::TemporaryDirectory::new("runebender-lilufo")
        .map_err(|error| error.to_string())?;
    let scratch = temporary.path();

    let report = lilufo::export_designspace(&doc, None, scratch)?;

    // Single-master static fonts open directly as one UFO without a DesignSpace wrapper.
    if !has_axes && report.master_count <= 1 {
        let _ = std::fs::remove_file(&report.designspace_path);
    }

    let mut warnings = Vec::new();
    if report.hoi_peak_count > 0 {
        warnings.push(format!(
            "{} Higher-Order Interpolation (HOI) peaks lowered into interactive variation masters.",
            report.hoi_peak_count
        ));
    }
    if let Some(specimens) = &doc.specimens
        && !specimens.sheets.is_empty()
    {
        warnings.push(format!(
            "Source includes {} calibrated specimen sheet(s) in specimens.json.",
            specimens.sheets.len()
        ));
    }

    let files = collect_text_files(scratch)?;
    Ok(ConversionResult {
        family_name,
        files,
        warnings,
    })
}

fn collect_text_files(root: &Path) -> Result<Vec<ConvertedFile>, String> {
    let mut files = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in std::fs::read_dir(&directory)
            .map_err(|error| format!("{}: {error}", directory.display()))?
        {
            let path = entry
                .map_err(|error| format!("{}: {error}", directory.display()))?
                .path();
            if path.is_dir() {
                pending.push(path);
                continue;
            }
            let relative = path
                .strip_prefix(root)
                .map_err(|error| error.to_string())?
                .components()
                .map(|part| part.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            let text = std::fs::read_to_string(&path)
                .map_err(|error| format!("{}: {error}", path.display()))?;
            files.push(ConvertedFile {
                path: relative,
                text,
            });
        }
    }
    files.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(files)
}

#[cfg(test)]
mod tests {
    use crate::font::project::Project;

    fn minimal_lilufo_json() -> &'static str {
        r#"{
  "font": {
    "format": "lilufo",
    "format_version": "0.1",
    "family_name": "Lilufo Test Sans",
    "upm": 1000,
    "version": [1, 0],
    "license": {"spdx": "OFL-1.1"}
  },
  "axes": {
    "axes": [{"tag": "wght", "name": "Weight", "min": 400, "default": 400, "max": 700}],
    "bookmarks": {
      "regular": {"at": {"wght": 400}},
      "bold": {"at": {"wght": 700}}
    }
  },
  "style": {
    "name": "Upright",
    "vertical_metrics": {
      "typo_ascender": 800,
      "typo_descender": -200,
      "typo_line_gap": 0,
      "win_ascent": 900,
      "win_descent": 250,
      "hhea_ascender": 800,
      "hhea_descender": -200,
      "hhea_line_gap": 0
    }
  },
  "glyphs": {
    "I": {
      "unicodes": ["U+0049"],
      "origin": {
        "at": "@regular",
        "width": 260,
        "contours": [
          {
            "id": "stem",
            "segments": [
              ["M", "bl", [80, 0]],
              ["L", "br", [180, 0]],
              ["L", "tr", [180, 700]],
              ["L", "tl", [80, 700]],
              ["Z"]
            ]
          }
        ]
      },
      "samples": [
        {
          "id": "bold",
          "at": "@bold",
          "width": 320,
          "contours": {
            "stem": {
              "bl": [[60, 0]],
              "br": [[260, 0]],
              "tr": [[260, 700]],
              "tl": [[60, 700]]
            }
          }
        }
      ]
    }
  }
}"#
    }

    #[test]
    fn open_single_file_and_directory_lilufo_in_project() {
        let temp = tempfile::tempdir().expect("tempdir");
        let single = temp.path().join("Test.lilufo.json");
        std::fs::write(&single, minimal_lilufo_json()).expect("write single file");

        let project = Project::load(&single).expect("load .lilufo.json");
        assert!(project.glyph_names().any(|name| name == "I"));
        let single_sources = project.glyph_sources("I").expect("glyph sources").len();
        assert!(
            single_sources >= 2,
            "expected multi-master lilufo sources, got {single_sources}"
        );

        let dir = temp.path().join("Test.lilufo");
        let doc = lilufo::load_path(&single).expect("load single");
        lilufo::save_dir(&doc, &dir).expect("save dir");

        let dir_project = Project::load(&dir).expect("load .lilufo directory");
        assert!(dir_project.glyph_names().any(|name| name == "I"));
        assert_eq!(
            dir_project
                .glyph_sources("I")
                .expect("dir glyph sources")
                .len(),
            single_sources
        );
    }
}
