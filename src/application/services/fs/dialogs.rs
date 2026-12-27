// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Native file and folder prompts used by application commands.

use std::path::{Path, PathBuf};

fn at(directory: &Path) -> rfd::FileDialog {
    rfd::FileDialog::new().set_directory(directory)
}

/// Pick a font source. macOS can select package directories such as UFOs.
pub(crate) fn font(directory: &Path) -> Option<PathBuf> {
    let dialog = at(directory).add_filter(
        "Font sources",
        &[
            "designspace",
            "glyphs",
            "glyphspackage",
            "fontra",
            "lilufo",
            "json",
            "jsonl",
            "babelfont",
            "ufo",
            "nufo",
            "otf",
            "ttf",
            "yaml",
            "yml",
        ],
    );
    #[cfg(target_os = "macos")]
    return dialog.pick_file_or_folder();
    #[cfg(not(target_os = "macos"))]
    dialog.pick_file()
}

/// Pick a destination directory.
pub(crate) fn folder(directory: &Path) -> Option<PathBuf> {
    at(directory).pick_folder()
}

/// Pick a destination `.lilufo` package for a specimen-bootstrapped or `.lilufo` font.
pub(crate) fn save_lilufo(directory: &Path, suggested_name: &str) -> Option<PathBuf> {
    at(directory)
        .add_filter("lilufo font package", &["lilufo"])
        .set_file_name(suggested_name)
        .save_file()
}

/// Pick one nodes graph.
pub(crate) fn nodes(directory: &Path) -> Option<PathBuf> {
    at(directory)
        .add_filter("Runebender nodes", &["json"])
        .pick_file()
}

/// Pick an explicit destination for one nodes graph without overwriting it in the dialog layer.
pub(crate) fn save_graph(directory: &Path, suggested_name: &str) -> Option<PathBuf> {
    at(directory)
        .add_filter("Runebender nodes", &["json"])
        .set_file_name(suggested_name)
        .save_file()
}

/// Pick the destination of a compiled font, with the selected format's extension.
pub(crate) fn save_font_export(
    directory: &Path,
    suggested_name: &str,
    format: &str,
    extension: &str,
) -> Option<PathBuf> {
    at(directory)
        .add_filter(format, &[extension])
        .set_file_name(suggested_name)
        .save_file()
}

/// Pick where to write one PNG image.
pub(crate) fn save_png(directory: &Path, suggested_name: &str) -> Option<PathBuf> {
    at(directory)
        .add_filter("PNG image", &["png"])
        .set_file_name(suggested_name)
        .save_file()
}

/// Pick one raster image.
pub(crate) fn image(directory: &Path) -> Option<PathBuf> {
    at(directory)
        .add_filter(
            "Images",
            &["png", "jpg", "jpeg", "gif", "webp", "tif", "tiff"],
        )
        .pick_file()
}

/// Pick one SVG file.
pub(crate) fn svg(directory: &Path) -> Option<PathBuf> {
    at(directory).add_filter("SVG", &["svg"]).pick_file()
}

/// Confirm replacing unsaved in-memory edits with the source tree on disk.
pub(crate) fn confirm_revert() -> bool {
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Warning)
        .set_title("Revert to Saved")
        .set_description("Discard all unsaved edits and reload the font sources from disk?")
        .set_buttons(rfd::MessageButtons::OkCancel)
        .show()
        == rfd::MessageDialogResult::Ok
}

/// Ask how to handle unsaved edits before a destructive application action.
pub(crate) fn dirty_decision(action: &str) -> crate::application::state::workspace::DirtyDecision {
    let result = rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Warning)
        .set_title("Unsaved Changes")
        .set_description(format!("Save changes before {action}?"))
        .set_buttons(rfd::MessageButtons::YesNoCancelCustom(
            "Save".into(),
            "Discard".into(),
            "Cancel".into(),
        ))
        .show();
    match result {
        rfd::MessageDialogResult::Yes => crate::application::state::workspace::DirtyDecision::Save,
        rfd::MessageDialogResult::No => {
            crate::application::state::workspace::DirtyDecision::Discard
        }
        rfd::MessageDialogResult::Custom(label) if label == "Save" => {
            crate::application::state::workspace::DirtyDecision::Save
        }
        rfd::MessageDialogResult::Custom(label) if label == "Discard" => {
            crate::application::state::workspace::DirtyDecision::Discard
        }
        _ => crate::application::state::workspace::DirtyDecision::Cancel,
    }
}

/// Ask the designer where to save after another writer changed the source.
pub(crate) fn save_conflict() -> super::host::SaveConflict {
    use super::host::SaveConflict;
    let result = rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Warning)
        .set_title("Font Changed on Disk")
        .set_description("Another writer changed this font since it was opened or saved. Where should these edits be saved?")
        .set_buttons(rfd::MessageButtons::YesNoCancelCustom("Save As…".into(), "Overwrite Disk Changes".into(), "Cancel".into()))
        .show();
    match result {
        rfd::MessageDialogResult::Yes => SaveConflict::SaveAs,
        rfd::MessageDialogResult::No => SaveConflict::Overwrite,
        rfd::MessageDialogResult::Custom(label) if label == "Save As…" => SaveConflict::SaveAs,
        rfd::MessageDialogResult::Custom(label) if label == "Overwrite Disk Changes" => {
            SaveConflict::Overwrite
        }
        _ => SaveConflict::Cancel,
    }
}
