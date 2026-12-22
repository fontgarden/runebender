// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Regression tests for editor document commands.

#![cfg(test)]

use super::*;
use masonry::kurbo::Point;

#[test]
fn a_reloaded_family_keeps_its_builder_config() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("Fixture.ufo");
    let mut font = norad::Font::new();
    font.default_layer_mut()
        .insert_glyph(norad::Glyph::new("A"));
    font.save(&path).unwrap();
    let config = directory.path().join("config.yaml");
    std::fs::write(&config, "sources: [Fixture.ufo]\nfamilyName: Initial\n").unwrap();

    let mut workspace = Workspace::open(&config).unwrap();
    assert!(workspace.save_with_conflict(|| SaveConflict::Cancel));
    assert!(
        workspace
            .source_roots
            .contains(&config.canonicalize().unwrap())
    );
    std::fs::write(
        &config,
        "sources: [Fixture.ufo]\nfamilyName: Revised Family\n",
    )
    .unwrap();
    workspace.reload_from_disk_inner(false);

    let family = workspace.font.family_build.as_ref().unwrap();
    assert_eq!(family.config.family_name.as_deref(), Some("Revised Family"));
    assert_eq!(
        workspace.font.document_source(),
        path.canonicalize().unwrap()
    );
}

#[test]
fn switch_family_source_switches_roman_and_italic_and_guards_unsaved() {
    let directory = tempfile::tempdir().unwrap();
    let roman_path = directory.path().join("Family-Regular.ufo");
    let italic_path = directory.path().join("Family-Italic.ufo");
    let mut roman = norad::Font::new();
    roman.font_info.italic_angle = Some(0.0);
    roman
        .default_layer_mut()
        .insert_glyph(norad::Glyph::new("A"));
    roman.save(&roman_path).unwrap();
    let mut italic = norad::Font::new();
    italic.font_info.italic_angle = Some(-11.0);
    italic
        .default_layer_mut()
        .insert_glyph(norad::Glyph::new("A"));
    italic.save(&italic_path).unwrap();
    let config = directory.path().join("config.yaml");
    std::fs::write(
        &config,
        "sources: [Family-Regular.ufo, Family-Italic.ufo]\nfamilyName: Family\n",
    )
    .unwrap();

    let mut workspace = Workspace::open(&config).unwrap();
    assert_eq!(workspace.font.family_source_index(), Some(0));
    assert_eq!(workspace.font.font_info().metrics.italic_angle, Some(0.0));

    // Unsaved edits block switching so work cannot be silently dropped.
    workspace.modified = true;
    assert!(!workspace.switch_family_source(1));
    assert_eq!(workspace.font.family_source_index(), Some(0));

    workspace.modified = false;
    assert!(workspace.switch_family_source(1));
    assert_eq!(workspace.font.family_source_index(), Some(1));
    assert_eq!(workspace.font.font_info().metrics.italic_angle, Some(-11.0));
    assert_eq!(
        workspace.font.family_build.as_ref().unwrap().sources.len(),
        2
    );
}

#[test]
fn background_save_keeps_edits_made_while_the_snapshot_is_pending() {
    use std::sync::mpsc;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let directory =
        std::env::temp_dir().join(format!("runebender-bg-save-{}-{nonce}", std::process::id()));
    std::fs::create_dir(&directory).unwrap();
    let path = directory.join("Fixture.ufo");
    let mut font = norad::Font::new();
    let mut glyph = norad::Glyph::new("A");
    glyph.width = 400.0;
    font.default_layer_mut().insert_glyph(glyph);
    font.save(&path).unwrap();
    let mut workspace = Workspace::open(&path).unwrap();
    let layer = workspace
        .font
        .project
        .document_sources()
        .next()
        .unwrap()
        .default_layer();
    let set_width = |workspace: &mut Workspace, width| {
        workspace
            .font
            .project
            .edit_document_layer("A", &layer, |draft| {
                draft.set_width(width)?;
                Ok(())
            })
            .unwrap();
        workspace.modified = true;
    };
    set_width(&mut workspace, 500.0);
    let (release, blocked) = mpsc::sync_channel(1);
    let _barrier = submit_document_job(move || {
        blocked.recv().unwrap();
        Ok(())
    })
    .unwrap();
    assert!(workspace.start_save_job(None, None));
    assert!(workspace.poll_file_job().is_none());
    set_width(&mut workspace, 600.0);
    release.send(()).unwrap();

    let deadline = Instant::now() + Duration::from_secs(5);
    let saved = loop {
        if let Some(saved) = workspace.poll_file_job() {
            break saved;
        }
        assert!(Instant::now() < deadline, "background save did not finish");
        std::thread::sleep(Duration::from_millis(5));
    };
    assert!(
        !saved,
        "the completed write is older than the live document"
    );
    assert!(workspace.modified);
    assert_eq!(
        workspace
            .font
            .project
            .document_layer("A", &layer)
            .unwrap()
            .width(),
        600.0
    );
    assert_eq!(
        norad::Font::load(&path)
            .unwrap()
            .get_glyph("A")
            .unwrap()
            .width,
        500.0
    );
    let destination = directory.join("Copy");
    std::fs::create_dir(&destination).expect("the Save As folder is selected before saving");
    let mut snapshot = workspace.font.project.snapshot_for_worker();
    let revision = snapshot.document_revision();
    snapshot.save_as(&destination).unwrap();
    let roots = project_roots(&snapshot);
    let saved = SavedFont {
        project: snapshot,
        fingerprint: source_fingerprint(&roots),
        roots,
        directory: Some(destination.clone()),
        overwritten: false,
        error: None,
    };
    workspace.inspector.features_edited = true;
    assert!(!workspace.finish_worker_save(revision, saved));
    assert!(destination.join("Fixture.ufo").exists());
    assert_eq!(workspace.font.document_source(), path);
    assert!(workspace.inspector.features_edited);
    std::fs::remove_dir_all(&directory).unwrap();
}

#[test]
fn dropped_font_cannot_replace_an_unapplied_feature_draft() {
    let mut app = AppState::open(None);
    let workspace = app.workspace.as_mut().unwrap();
    workspace.inspector.features_edited = true;
    let id = workspace.document_id;
    assert!(!app.open_path(FsPath::new("Other.ufo")));
    let workspace = app.workspace.as_ref().unwrap();
    assert_eq!(workspace.document_id, id);
    assert!(workspace.inspector.features_edited);
}

fn projected_glyph(session: &Session) -> norad::Glyph {
    session
        .projected_glyph()
        .expect("an editor session has a canonical layer")
}

#[test]
fn imported_babelfont_starts_unsaved() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/babelfont/Basic.babelfont");
    let workspace = Workspace::open(&path).expect("the Babelfont fixture opens");
    assert!(workspace.modified, "an imported copy needs to be saved");
    assert!(workspace.font.project.is_modified());
    assert!(!path.with_extension("ufo").exists());
}

#[cfg(feature = "integration-fonts")]
fn copy_tree(source: &std::path::Path, destination: &std::path::Path) {
    std::fs::create_dir_all(destination).expect("the destination directory is created");
    for entry in std::fs::read_dir(source).expect("the source directory is readable") {
        let entry = entry.expect("the source entry is readable");
        let from = entry.path();
        let to = destination.join(entry.file_name());
        if entry
            .file_type()
            .expect("the source type is readable")
            .is_dir()
        {
            copy_tree(&from, &to);
        } else {
            std::fs::copy(&from, &to).expect("the source file is copied");
        }
    }
}

fn two_master_designspace(label: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!(
        "runebender-xilem-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the system clock is after the Unix epoch")
            .as_nanos(),
    ));
    std::fs::create_dir_all(&dir).expect("the fixture directory is created");
    norad::Font::new()
        .save(dir.join("Regular.ufo"))
        .expect("the regular master saves");
    norad::Font::new()
        .save(dir.join("Bold.ufo"))
        .expect("the bold master saves");
    let designspace = dir.join("Test.designspace");
    std::fs::write(
        &designspace,
        r#"<?xml version='1.0' encoding='UTF-8'?>
<designspace format="4.0">
  <axes><axis name="Weight" tag="wght" minimum="400" default="400" maximum="700"/></axes>
  <sources>
<source familyname="Test" stylename="Regular" filename="Regular.ufo">
  <location><dimension name="Weight" xvalue="400"/></location>
</source>
<source familyname="Test" stylename="Bold" filename="Bold.ufo">
  <location><dimension name="Weight" xvalue="700"/></location>
</source>
  </sources>
</designspace>"#,
    )
    .expect("the designspace fixture saves");
    (dir, designspace)
}

#[test]
fn source_commands_preserve_glyph_history_across_removal_and_reorder() {
    let (dir, designspace) = two_master_designspace("source-commands");
    let mut app = Workspace::open(&designspace).unwrap();
    app.filters.filter = "A".into();
    app.new_glyph();
    app.set_master(1);
    app.mode = Mode::Overview;
    app.selected = app.font.index_of("A");
    let old_width = app.font.font_snapshot().get_glyph("A").unwrap().width;
    app.overview_set_advance("750".into());
    let source = app.font.project.source_id(1).unwrap();
    let address = app.font.active_layer_address("A").unwrap();
    assert_eq!(
        app.font.project.document_layer_history_depth(
            &address,
            runebender::font::history::HistoryDirection::Undo,
        ),
        1
    );
    app.font.project.move_source(source, 0).unwrap();
    app.font.rebuild_cache();
    app.refresh_source_views();
    assert_eq!(app.font.project.source_index(source), Some(0));
    app.font.project.remove_source(source).unwrap();
    app.font.rebuild_cache();
    app.refresh_source_views();
    assert!(app.font.project.source_index(source).is_none());
    app.undo_active_edit(false);
    assert_eq!(app.font.project.source_index(source), Some(0));
    app.undo_active_edit(false);
    assert_eq!(app.font.project.source_index(source), Some(1));
    app.mode = Mode::Overview;
    app.undo_active_edit(false);
    assert_eq!(
        app.font.font_snapshot().get_glyph("A").unwrap().width,
        old_width
    );
    app.set_axis(0, 550.0);
    app.font
        .project
        .add_interpolated_source(
            "Medium",
            "Medium.ufo",
            &app.font.project.preview_location().clone(),
        )
        .unwrap();
    app.font.rebuild_cache();
    app.refresh_source_views();
    assert_eq!(app.font.master_count(), 3);
    assert_eq!(
        app.font.master_names()[app.font.active()].as_str(),
        "Medium"
    );
    assert!(app.save());
    assert!(dir.join("Medium.ufo").exists());
    let reopened = Workspace::open(&designspace).unwrap();
    assert_eq!(reopened.font.master_count(), 3);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn opens_an_empty_ufo_and_creates_its_first_glyph() {
    let path = std::env::temp_dir().join(format!(
        "runebender-xilem-empty-{}-{}.ufo",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the system clock is after the Unix epoch")
            .as_nanos(),
    ));
    norad::Font::new()
        .save(&path)
        .expect("the empty UFO fixture saves");

    let mut workspace = Workspace::open(&path).expect("an empty UFO opens");
    let document_id = workspace.document_id;
    assert!(matches!(workspace.mode, Mode::Overview));
    for title in [
        "Global Scripts",
        "Editor Layers",
        "Glyph",
        "Editor Glyph",
        "Mark",
        "Path Operations",
        "Background",
        "Measure",
    ] {
        assert!(workspace.collapsed.contains(title));
    }
    for title in [
        "Categories",
        "Filters",
        "Sidebar Spacing",
        "Axes",
        "Masters",
        "Curves",
        "Coordinates",
        "Transformations",
    ] {
        assert!(!workspace.collapsed.contains(title));
    }
    assert!(workspace.font.glyphs.is_empty());
    assert_eq!(workspace.selected, None);
    assert!(workspace.tabs.is_empty());

    workspace.filters.filter = "A".into();
    workspace.new_glyph();
    assert_eq!(workspace.font.glyphs.len(), 1);
    assert_eq!(workspace.font.glyphs[0].name, "A");
    assert_eq!(workspace.session.glyph_name, "A");
    assert!(matches!(workspace.mode, Mode::Editor(0)));
    assert_eq!(workspace.tabs.len(), 1);
    assert!(!workspace.collapsed.contains("Coordinates"));
    assert!(!workspace.collapsed.contains("Curves"));
    assert!(!workspace.collapsed.contains("Transformations"));
    for key in [
        "Proof",
        "Editor Glyph",
        "Editor Layers",
        "Path Operations",
        "Measure",
    ] {
        assert!(workspace.collapsed.contains(key));
    }

    workspace.save();
    workspace.list = true;
    workspace.detail = true;
    workspace.left_collapsed = true;
    workspace.right_collapsed = true;
    workspace.filters.search_mode = 2;
    workspace.filters.search_case = true;
    workspace.filters.search_regex = true;
    workspace.filters.filter = "A".into();
    workspace.rebuild_search_regex();
    workspace.revert_to_saved();
    assert_ne!(workspace.document_id, document_id);
    assert!(workspace.list);
    assert!(workspace.detail);
    assert!(workspace.left_collapsed);
    assert!(workspace.right_collapsed);
    assert_eq!(workspace.filters.search_mode, 2);
    assert!(workspace.filters.search_case);
    assert!(workspace.filters.search_regex);
    assert!(workspace.filters.search_re.is_some());

    std::fs::remove_dir_all(path).expect("the empty UFO fixture is removed");
}

#[test]
fn grid_modifiers_preserve_the_primary_and_extend_the_selection() {
    let path = std::env::temp_dir().join(format!(
        "runebender-xilem-grid-selection-{}-{}.ufo",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the system clock is after the Unix epoch")
            .as_nanos(),
    ));
    norad::Font::new()
        .save(&path)
        .expect("the empty UFO fixture saves");
    let mut workspace = Workspace::open(&path).expect("the fixture opens");
    for name in ["A", "B", "C"] {
        workspace.mode = Mode::Overview;
        workspace.filters.filter = name.into();
        workspace.new_glyph();
    }
    workspace.mode = Mode::Overview;
    workspace.filters.filter.clear();

    workspace.grid_select(0, false, false);
    workspace.grid_select(2, true, false);
    assert_eq!(workspace.selected, Some(2));
    assert_eq!(
        *workspace.multi_selected,
        std::collections::HashSet::from([0, 2])
    );

    workspace.grid_select(1, false, true);
    assert_eq!(workspace.selected, Some(1));
    assert_eq!(
        *workspace.multi_selected,
        std::collections::HashSet::from([0, 1, 2]),
        "shift-click extends rather than discards an existing multi-selection"
    );

    std::fs::remove_dir_all(path).expect("the fixture is removed");
}

#[cfg(feature = "integration-fonts")]
#[test]
fn disposable_virtua_edit_undo_save_reopen_preserves_unrelated_data() {
    let source = crate::integration_fonts::dir();
    let root = std::env::temp_dir().join(format!(
        "runebender-xilem-virtua-trial-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the system clock is after the Unix epoch")
            .as_nanos(),
    ));
    let copied = root.join("sources");
    copy_tree(&source, &copied);
    let designspace = copied.join("VirtuaGrotesk.designspace");
    let designspace_before = std::fs::read(&designspace).expect("the designspace is readable");

    let mut workspace = Workspace::open(&designspace).expect("the disposable designspace opens");
    assert_eq!(workspace.font.master_count(), 2);
    assert_eq!(workspace.font.master_name(0), "Regular");
    assert_eq!(workspace.font.master_name(1), "Bold");
    let arabic = runebender::ui::sidebar::language_groups()
        .iter()
        .position(|group| group.label == "Arabic")
        .expect("the Arabic script filter exists");
    assert!(workspace.language_count(arabic) >= 300);
    workspace.filters.sel = Sel::Language(arabic);
    let arabic_cells = workspace.filtered_cells();
    assert!(
        arabic_cells
            .iter()
            .any(|cell| cell.name.as_ref() == "beh-ar")
    );
    assert!(
        arabic_cells
            .iter()
            .any(|cell| cell.name.as_ref() == "beh-ar.init")
    );
    assert!(!arabic_cells.iter().any(|cell| cell.name.as_ref() == "R"));
    workspace.filters.sel = Sel::Category(GlyphCategory::All);

    for (name, unicode) in [
        ("R", Some('R')),
        ("beh-ar", Some('\u{0628}')),
        ("kasra-ar", Some('\u{0650}')),
        ("lam_alef-ar", None),
    ] {
        workspace.filters.filter = name.into();
        let cells = workspace.filtered_cells();
        assert!(cells.iter().any(|cell| cell.name.as_ref() == name));
        let index = workspace.font.index_of(name).expect("the glyph is indexed");
        let source_glyph = workspace
            .font
            .font_snapshot()
            .get_glyph(name)
            .expect("the source glyph exists")
            .clone();
        workspace.open_glyph(index);
        assert_eq!(projected_glyph(&workspace.session), source_glyph);
        assert_eq!(workspace.inspector.name_buf, name);
        assert_eq!(
            workspace.inspector.unicode_buf,
            unicode
                .map(|character| format!("{:04X}", character as u32))
                .unwrap_or_default()
        );
        assert_eq!(workspace.session.advance(), source_glyph.width);
    }
    workspace.filters.filter.clear();
    workspace.set_master(1);
    assert_eq!(workspace.font.master_name(workspace.font.active()), "Bold");
    assert_eq!(workspace.session.glyph_name, "lam_alef-ar");
    workspace.set_master(0);
    assert_eq!(
        workspace.font.master_name(workspace.font.active()),
        "Regular"
    );

    let index = workspace.font.index_of("R").expect("Virtua contains R");
    workspace.open_glyph(index);
    let original_x = projected_glyph(&workspace.session).contours[0].points[0].x;
    let original_width = workspace.session.advance();
    let original_anchor_count = workspace.session.anchor_points().len();

    workspace.apply_op(|session| {
        session
            .selection
            .insert(session.point_id_at(0, 0).expect("first glyph point"));
        session.nudge(2.0, 0.0)
    });
    workspace.set_advance_from_buf(format!("{}", original_width + 4.0));
    workspace.apply_op(|session| {
        session.add_anchor(123.0, 456.0);
        true
    });
    assert!(workspace.modified);

    for _ in 0..3 {
        workspace.undo_active_edit(false);
    }
    assert_eq!(
        projected_glyph(&workspace.session).contours[0].points[0].x,
        original_x
    );
    assert_eq!(workspace.session.advance(), original_width);
    assert_eq!(
        workspace.session.anchor_points().len(),
        original_anchor_count
    );
    for _ in 0..3 {
        workspace.undo_active_edit(true);
    }
    assert_eq!(
        projected_glyph(&workspace.session).contours[0].points[0].x,
        original_x + 2.0
    );
    assert_eq!(workspace.session.advance(), original_width + 4.0);
    assert_eq!(
        workspace.session.anchor_points().len(),
        original_anchor_count + 1
    );

    // Anchor edits can realign dependent composites.
    // Save/reopen must preserve the complete post-edit document, including those changes.
    let expected_fonts: Vec<norad::Font> = workspace
        .font
        .project
        .document_sources()
        .map(|source| {
            workspace
                .font
                .project
                .encode_ufo_source(source.id())
                .unwrap()
        })
        .collect();

    assert!(workspace.save());
    assert!(!workspace.modified);
    assert_eq!(
        std::fs::read(&designspace).expect("the designspace remains readable"),
        designspace_before,
        "saving masters must not rewrite their relative designspace paths"
    );

    let reopened = Workspace::open(&designspace).expect("the saved designspace reopens");
    let reopened_font = reopened.font.font_snapshot();
    let reopened_r = reopened_font.get_glyph("R").expect("R survives reopening");
    assert_eq!(reopened_r.contours[0].points[0].x, original_x + 2.0);
    assert_eq!(reopened_r.width, original_width + 4.0);
    assert_eq!(reopened_r.anchors.len(), original_anchor_count + 1);

    for (master_index, expected) in expected_fonts.into_iter().enumerate() {
        let source = reopened.font.project.source_id(master_index).unwrap();
        let actual = reopened.font.project.encode_ufo_source(source).unwrap();
        assert_eq!(
            actual, expected,
            "save/reopen preserves every edited and unrelated glyph"
        );
    }

    std::fs::remove_dir_all(root).expect("the disposable Virtua copy is removed");
}

#[test]
fn reload_keeps_open_tabs_and_their_viewports() {
    let path = std::env::temp_dir().join(format!(
        "runebender-xilem-tabs-reload-{}-{}.ufo",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the system clock is after the Unix epoch")
            .as_nanos(),
    ));
    norad::Font::new()
        .save(&path)
        .expect("the empty UFO fixture saves");
    let mut workspace = Workspace::open(&path).expect("the fixture opens");
    workspace.filters.filter = "A".into();
    workspace.new_glyph();
    workspace.new_tab();
    workspace.filters.filter = "B".into();
    workspace.new_glyph();
    let mut session = (*workspace.session).clone();
    session.viewport.offset = kurbo::Vec2::new(40.0, 50.0);
    session.viewport.zoom = 2.0;
    workspace.session = Arc::new(session);
    workspace.set_editor_text("B beside beh \u{0628}".into());
    workspace.preview.preview_text = "B preview \u{0628}".into();
    workspace.preview.preview_visible = false;
    workspace.text_dir = Some(runebender::text::buffer::TextDirection::RightToLeft);
    workspace
        .text_feature_overrides
        .insert("rlig".into(), false);
    workspace.text_script = Some("arab".into());
    workspace.text_language = Some("ur".into());
    workspace.park();
    workspace.activate_tab(0);
    let mut session = (*workspace.session).clone();
    session.viewport.offset = kurbo::Vec2::new(10.0, 20.0);
    session.viewport.zoom = 1.5;
    workspace.session = Arc::new(session);
    workspace.park();
    workspace.activate_tab(1);
    workspace.save();

    workspace.reload_from_disk();

    assert_eq!(workspace.tabs.len(), 2);
    assert_eq!(workspace.tabs[0].session.glyph_name, "A");
    assert_eq!(workspace.tabs[1].session.glyph_name, "B");
    assert_eq!(workspace.active_tab, 1);
    assert_eq!(workspace.session.glyph_name, "B");
    assert_eq!(workspace.tabs[0].session.viewport.offset.x, 10.0);
    assert_eq!(workspace.tabs[0].session.viewport.offset.y, 20.0);
    assert_eq!(workspace.tabs[0].session.viewport.zoom, 1.5);
    assert_eq!(workspace.session.viewport.offset.x, 40.0);
    assert_eq!(workspace.session.viewport.offset.y, 50.0);
    assert_eq!(workspace.session.viewport.zoom, 2.0);
    assert_eq!(workspace.initial_text, "B beside beh \u{0628}");
    assert_eq!(workspace.preview.preview_text, "B preview \u{0628}");
    assert!(!workspace.preview.preview_visible);
    assert_eq!(
        workspace.text_dir,
        Some(runebender::text::buffer::TextDirection::RightToLeft)
    );
    assert_eq!(workspace.text_feature_overrides.get("rlig"), Some(&false));
    assert_eq!(workspace.text_script.as_deref(), Some("arab"));
    assert_eq!(workspace.text_language.as_deref(), Some("ur"));

    std::fs::remove_dir_all(path).expect("the empty UFO fixture is removed");
}

#[test]
fn navigation_stays_clean_and_external_reload_never_overwrites_unsaved_work() {
    let path = std::env::temp_dir().join(format!(
        "runebender-xilem-external-reload-{}-{}.ufo",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the system clock is after the Unix epoch")
            .as_nanos(),
    ));
    let mut font = norad::Font::new();
    font.default_layer_mut()
        .insert_glyph(norad::Glyph::new("A"));
    font.save(&path).expect("the fixture saves");

    let mut workspace = Workspace::open(&path).expect("the fixture opens");
    let index = workspace.font.index_of("A").expect("A exists");
    workspace.open_glyph(index);
    workspace.back_to_overview();
    assert!(!workspace.modified, "navigation alone is not an edit");

    workspace.open_glyph(index);
    workspace.set_advance_from_buf("604".into());
    assert!(workspace.modified);
    let unsaved_width = workspace.session.advance();

    let mut external = norad::Font::load(&path).expect("the fixture reloads externally");
    external
        .default_layer_mut()
        .get_glyph_mut("A")
        .expect("external A exists")
        .width = 712.0;
    external.save(&path).expect("the external change saves");
    workspace.reload_from_disk();

    assert_eq!(workspace.session.advance(), unsaved_width);
    assert_eq!(
        workspace.note,
        "sources changed on disk; Save As preserves your edits, or Revert to Saved accepts disk changes"
    );
    assert!(workspace.modified);
    assert!(!workspace.save_with_conflict(|| SaveConflict::Cancel));
    assert!(workspace.modified);
    assert_eq!(
        norad::Font::load(&path)
            .unwrap()
            .get_glyph("A")
            .unwrap()
            .width,
        712.0
    );
    assert!(workspace.save_with_conflict(|| SaveConflict::Overwrite));
    assert!(
        workspace.note.ends_with("over changes made on disk"),
        "{}",
        workspace.note
    );
    let written = norad::Font::load(&path).expect("the source remains readable");
    assert_eq!(written.get_glyph("A").unwrap().width, unsaved_width);

    // an external change after that is taken by Revert to Saved
    let mut external = norad::Font::load(&path).expect("the saved source loads");
    external
        .default_layer_mut()
        .get_glyph_mut("A")
        .expect("A exists")
        .width = 712.0;
    external.save(&path).expect("the external change saves");
    workspace.revert_to_saved();
    assert_eq!(workspace.session.advance(), 712.0);
    assert!(!workspace.modified);

    std::fs::remove_dir_all(path).expect("the fixture is removed");
}

#[test]
fn external_feature_include_changes_block_overwriting_save() {
    let directory = std::env::temp_dir().join(format!(
        "runebender-xilem-feature-watch-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the system clock is after the Unix epoch")
            .as_nanos(),
    ));
    let source = directory.join("Source.ufo");
    std::fs::create_dir(&directory).expect("the fixture directory is created");
    let mut font = norad::Font::new();
    font.features = "include(shared.fea);".into();
    font.save(&source).expect("the source fixture saves");
    let dependency = source.join("shared.fea");
    std::fs::write(&dependency, "# original dependency\n").expect("the dependency fixture saves");
    let mut workspace = Workspace::open(&source).expect("the source fixture opens");
    workspace.filters.filter = "A".into();
    workspace.new_glyph();
    assert!(workspace.modified);

    std::fs::write(&dependency, "# external replacement\n")
        .expect("the dependency changes externally");

    assert!(!workspace.save_with_conflict(|| SaveConflict::Cancel));
    assert!(workspace.modified);
    assert!(norad::Font::load(&source).unwrap().get_glyph("A").is_none());
    assert_eq!(
        std::fs::read_to_string(&dependency).unwrap(),
        "# external replacement\n"
    );
    std::fs::remove_dir_all(directory).expect("the fixture directory is removed");
}

#[test]
fn a_save_event_does_not_reload_away_undo_history() {
    let path = std::env::temp_dir().join(format!(
        "runebender-xilem-own-save-{}-{}.ufo",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the system clock is after the Unix epoch")
            .as_nanos(),
    ));
    let mut font = norad::Font::new();
    let mut glyph = norad::Glyph::new("A");
    glyph.width = 500.0;
    font.default_layer_mut().insert_glyph(glyph);
    font.save(&path).expect("the fixture saves");

    let mut workspace = Workspace::open(&path).expect("the fixture opens");
    workspace.open_glyph(0);
    workspace.set_advance_from_buf("620".into());
    let address = workspace
        .font
        .active_layer_address("A")
        .expect("A has an active canonical layer");
    assert!(workspace.save());
    assert_eq!(
        workspace.note,
        format!("Saved {}", path.file_name().unwrap().to_string_lossy())
    );
    assert!(workspace.font.project.can_replay_document_layer_history(
        &address,
        runebender::font::history::HistoryDirection::Undo,
    ));
    workspace.reload_from_disk();
    assert_eq!(workspace.session.advance(), 620.0);
    assert!(workspace.font.project.can_replay_document_layer_history(
        &address,
        runebender::font::history::HistoryDirection::Undo,
    ));
    workspace.undo_active_edit(false);
    assert_eq!(workspace.session.advance(), 500.0);
    workspace.revert_to_saved();
    assert_eq!(workspace.session.advance(), 620.0);
    assert!(!workspace.modified);
    std::fs::remove_dir_all(path).expect("the fixture is removed");
}

#[test]
fn glyph_metadata_validates_undoes_and_survives_save_reopen() {
    let path = std::env::temp_dir().join(format!(
        "runebender-xilem-metadata-{}-{}.ufo",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the system clock is after the Unix epoch")
            .as_nanos(),
    ));
    let mut font = norad::Font::new();
    let mut glyph = norad::Glyph::new("A");
    glyph.width = 500.0;
    let mut contour = norad::Contour::default();
    for (x, y) in [(50.0, 0.0), (450.0, 0.0), (450.0, 700.0), (50.0, 700.0)] {
        contour.points.push(norad::ContourPoint::new(
            x,
            y,
            norad::PointType::Line,
            false,
            None,
            None,
        ));
    }
    glyph.contours.push(contour);
    font.default_layer_mut().insert_glyph(glyph);
    font.default_layer_mut()
        .insert_glyph(norad::Glyph::new("B"));
    font.save(&path).expect("the metadata fixture saves");

    let mut workspace = Workspace::open(&path).expect("the metadata fixture opens");
    let index = workspace.font.index_of("A").expect("A exists");
    workspace.open_glyph(index);
    let original = projected_glyph(&workspace.session);

    workspace.set_advance_from_buf("NaN".into());
    workspace.set_lsb_from_buf("inf".into());
    workspace.set_rsb_from_buf("-inf".into());
    workspace.set_unicode_from_buf("not hex".into());
    workspace.inspector.name_buf = "B".into();
    workspace.commit_rename();
    assert_eq!(projected_glyph(&workspace.session), original);
    assert!(!workspace.modified, "invalid fields do not dirty the font");
    assert_eq!(workspace.inspector.name_buf, "A");
    assert_eq!(workspace.note, "Cannot rename A to B");

    workspace.set_unicode_from_buf("U+0628".into());
    assert_eq!(workspace.session.codepoint(), Some('\u{0628}'));
    workspace.undo_active_edit(false);
    assert_eq!(workspace.session.codepoint(), None);
    workspace.undo_active_edit(true);
    assert_eq!(workspace.session.codepoint(), Some('\u{0628}'));

    workspace.set_mark(Some("blue".into()));
    let marked = projected_glyph(&workspace.session);
    assert_eq!(
        marked
            .lib
            .get(runebender::font::model::glyph_metadata::MARK_LABEL_KEY),
        Some(&plist::Value::String("blue".into()))
    );
    assert!(
        marked
            .lib
            .contains_key(runebender::font::model::glyph_metadata::MARK_COLOR_KEY)
    );
    workspace.undo_active_edit(false);
    let unmarked = projected_glyph(&workspace.session);
    assert!(
        !unmarked
            .lib
            .contains_key(runebender::font::model::glyph_metadata::MARK_LABEL_KEY)
    );
    workspace.undo_active_edit(true);

    workspace.set_advance_from_buf("620".into());
    assert_eq!(workspace.session.advance(), 620.0);
    workspace.undo_active_edit(false);
    assert_eq!(workspace.session.advance(), 500.0);
    workspace.undo_active_edit(true);
    assert_eq!(workspace.session.advance(), 620.0);

    let before = workspace.session.side_bearings().expect("A has ink");
    workspace.set_lsb_from_buf("80".into());
    let shifted = workspace
        .session
        .side_bearings()
        .expect("shifted A has ink");
    assert_eq!(shifted.lsb, 80);
    assert_eq!(
        shifted.advance, before.advance,
        "LSB keeps the advance fixed"
    );
    assert_eq!(shifted.rsb, before.rsb - 30);
    workspace.undo_active_edit(false);
    let restored = workspace
        .session
        .side_bearings()
        .expect("restored A has ink");
    assert_eq!(restored.lsb, before.lsb);
    assert_eq!(restored.rsb, before.rsb);
    assert_eq!(restored.advance, before.advance);

    workspace.set_rsb_from_buf("200".into());
    assert_eq!(
        workspace.session.side_bearings().expect("A has ink").rsb,
        200
    );
    workspace.inspector.name_buf = "A.alt".into();
    workspace.commit_rename();
    assert_eq!(workspace.session.glyph_name, "A.alt");
    assert_eq!(workspace.note, "Renamed A to A.alt");
    workspace.undo_active_edit(false);
    assert_eq!(workspace.session.glyph_name, "A");
    assert_eq!(workspace.note, "Undid rename to A");
    workspace.undo_active_edit(false);
    assert_eq!(
        workspace.session.advance(),
        620.0,
        "the older RSB edit follows the rename"
    );
    workspace.undo_active_edit(true);
    assert_eq!(workspace.session.advance(), 650.0);
    workspace.undo_active_edit(true);
    assert_eq!(workspace.session.glyph_name, "A.alt");
    assert_eq!(workspace.note, "Redid rename to A.alt");
    assert!(workspace.modified);
    assert!(workspace.save());

    let reopened = Workspace::open(&path).expect("the saved metadata fixture reopens");
    let reopened_font = reopened.font.font_snapshot();
    assert!(reopened_font.get_glyph("A").is_none());
    let glyph = reopened_font
        .get_glyph("A.alt")
        .expect("the renamed glyph survives reopening");
    assert_eq!(glyph.width, 650.0);
    assert_eq!(glyph.codepoints.iter().collect::<Vec<_>>(), ['\u{0628}']);
    assert_eq!(
        glyph
            .lib
            .get(runebender::font::model::glyph_metadata::MARK_LABEL_KEY),
        Some(&plist::Value::String("blue".into()))
    );
    std::fs::remove_dir_all(path).expect("the metadata fixture is removed");
}

#[test]
fn unicode_and_rename_undo_atomically_across_masters() {
    let (dir, designspace) = two_master_designspace("metadata-masters");
    for source in [dir.join("Regular.ufo"), dir.join("Bold.ufo")] {
        let mut font = norad::Font::load(&source).expect("the master reloads");
        let mut glyph = norad::Glyph::new("A");
        glyph.width = 500.0;
        font.default_layer_mut().insert_glyph(glyph);
        font.save(&source).expect("the master with A saves");
    }
    let mut workspace = Workspace::open(&designspace).expect("the designspace opens");
    let index = workspace.font.index_of("A").expect("A exists");
    workspace.open_glyph(index);

    workspace.set_unicode_from_buf("U+0628".into());
    assert_eq!(
        workspace.font.project.document_glyph_codepoints("A"),
        Some(vec![vec!['\u{0628}']; 2])
    );
    workspace.undo_active_edit(false);
    assert_eq!(
        workspace.font.project.document_glyph_codepoints("A"),
        Some(vec![Vec::new(), Vec::new()])
    );
    workspace.undo_active_edit(true);
    assert_eq!(
        workspace.font.project.document_glyph_codepoints("A"),
        Some(vec![vec!['\u{0628}']; 2])
    );

    workspace.inspector.name_buf = "beh.test".into();
    workspace.commit_rename();
    assert!(workspace.font.project.document_glyph("beh.test").is_some());
    workspace.undo_active_edit(false);
    assert!(workspace.font.project.document_glyph("A").is_some());
    workspace.undo_active_edit(true);
    assert!(workspace.font.project.document_glyph("beh.test").is_some());

    workspace.back_to_overview();
    workspace.overview_set_unicode("0041".into());
    assert_eq!(
        workspace.font.project.document_glyph_codepoints("beh.test"),
        Some(vec![vec!['A']; 2])
    );
    workspace.undo_active_edit(false);
    assert_eq!(
        workspace.font.project.document_glyph_codepoints("beh.test"),
        Some(vec![vec!['\u{0628}']; 2])
    );
    workspace.undo_active_edit(true);
    workspace.overview_set_advance("700".into());
    assert_eq!(
        workspace
            .font
            .font_snapshot()
            .get_glyph("beh.test")
            .unwrap()
            .width,
        700.0
    );
    workspace.undo_active_edit(false);
    assert_eq!(
        workspace
            .font
            .font_snapshot()
            .get_glyph("beh.test")
            .unwrap()
            .width,
        500.0
    );
    workspace.undo_active_edit(true);
    assert_eq!(
        workspace
            .font
            .font_snapshot()
            .get_glyph("beh.test")
            .unwrap()
            .width,
        700.0
    );

    assert!(workspace.save());
    let reopened = Workspace::open(&designspace).expect("saved masters reopen");
    for source in reopened.font.project.document_sources() {
        let snapshot = reopened
            .font
            .project
            .encode_ufo_source(source.id())
            .unwrap();
        let glyph = snapshot.get_glyph("beh.test").expect("rename persisted");
        assert!(glyph.codepoints.contains('A'));
    }
    std::fs::remove_dir_all(dir).expect("the fixture is removed");
}

#[test]
fn reload_keeps_the_active_master_of_a_designspace() {
    let (dir, designspace) = two_master_designspace("designspace-reload");
    let mut workspace = Workspace::open(&designspace).expect("the designspace opens");
    assert_eq!(workspace.font.master_names().len(), 2);
    workspace.set_master(1);

    workspace.reload_from_disk();

    assert_eq!(workspace.font.master_names().len(), 2);
    assert_eq!(workspace.font.active(), 1);
    assert_eq!(workspace.font.master_name(1), "Bold");
    std::fs::remove_dir_all(dir).expect("the designspace fixture is removed");
}

#[test]
fn overview_axes_preview_and_return_to_the_editable_master() {
    use kurbo::Shape as _;
    let (dir, designspace) = two_master_designspace("overview-axis");
    for (file, width) in [("Regular.ufo", 100.0), ("Bold.ufo", 300.0)] {
        let mut font = norad::Font::new();
        let mut glyph = norad::Glyph::new("A");
        glyph.codepoints.set(['A']);
        glyph.width = 500.0;
        glyph.contours.push(norad::Contour::new(
            [(0.0, 0.0), (width, 0.0), (width, 400.0), (0.0, 400.0)]
                .into_iter()
                .map(|(x, y)| {
                    norad::ContourPoint::new(x, y, norad::PointType::Line, false, None, None)
                })
                .collect(),
            None,
        ));
        font.default_layer_mut().insert_glyph(glyph);
        font.save(dir.join(file)).unwrap();
    }
    let mut app = Workspace::open(&designspace).unwrap();
    let i = app.font.index_of("A").unwrap();
    app.set_axis(0, 550.0);
    assert_eq!(app.cells[i].outline.bounding_box().width(), 200.0);
    app.set_master(0);
    assert!(app.on_active_master());
    assert_eq!(app.cells[i].outline.bounding_box().width(), 100.0);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn off_master_preview_distinguishes_incompatible_glyphs() {
    let (dir, designspace) = two_master_designspace("incompatible-axis-status");
    let mut workspace = Workspace::open(&designspace).expect("the designspace opens");
    workspace.filters.filter = "A".into();
    workspace.new_glyph();
    workspace.set_axis(0, 550.0);
    assert!(!workspace.on_active_master());
    assert!(workspace.font.incompatibility_detail("A").is_none());

    let source = workspace
        .font
        .project
        .source_id(1)
        .expect("the second source exists");
    let layer = workspace
        .font
        .project
        .document_source(source)
        .expect("the second source is canonical")
        .default_layer();
    workspace
        .font
        .project
        .edit_document_layer("A", &layer, |draft| {
            draft.add_shape_contour(kurbo::Rect::new(10.0, 20.0, 11.0, 21.0), false)?;
            Ok(())
        })
        .expect("the second source outline changes");
    workspace.font.project.recheck_compat("A");

    let detail = workspace
        .font
        .incompatibility_detail("A")
        .expect("the mismatched outlines have a diagnostic");
    assert!(detail.contains("Regular"));
    assert!(detail.contains("Bold"));
    assert!(workspace.interp_preview().is_none());

    std::fs::remove_dir_all(dir).expect("the designspace fixture is removed");
}

#[test]
fn save_as_retargets_and_reopens_a_complete_designspace_copy() {
    let (dir, designspace) = two_master_designspace("designspace-save-as");
    let original_designspace = std::fs::read(&designspace).expect("the source is readable");
    for ufo in ["Regular.ufo", "Bold.ufo"] {
        let source = dir.join(ufo);
        let mut font = norad::Font::load(&source).expect("the source UFO loads");
        font.features = "include(../shared.fea);".into();
        let layer = font
            .layers
            .new_layer("Sketch")
            .expect("the test layer is new");
        let mut glyph = norad::Glyph::new("guide");
        glyph.width = 321.0;
        layer.insert_glyph(glyph);
        font.font_info.note = Some("save-as metadata".into());
        font.save(&source).expect("the source features save");
        std::fs::write(
            source.join("lib.plist"),
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>com.runebender.roundtrip</key><string>kept</string></dict></plist>"#,
        )
        .expect("the fixture lib is written");
    }
    std::fs::write(dir.join("shared.fea"), "# shared Save As include\n")
        .expect("the shared feature include is written");
    let mut workspace = Workspace::open(&designspace).expect("the designspace opens");

    let copy = dir.join("copy");
    std::fs::create_dir(&copy).expect("the copy directory is created");
    assert!(workspace.save_as_to(&copy));
    let copied_designspace = copy.join("Test.designspace");
    assert_eq!(workspace.font.document_source(), copied_designspace);
    assert_eq!(
        std::fs::read(&designspace).expect("the original remains readable"),
        original_designspace,
        "Save As must not rewrite the original designspace"
    );

    let copied_doc = norad::designspace::DesignSpaceDocument::load(&copied_designspace)
        .expect("the copied designspace loads");
    assert_eq!(
        copied_doc
            .sources
            .iter()
            .map(|source| source.filename.as_str())
            .collect::<Vec<_>>(),
        ["Regular.ufo", "Bold.ufo"]
    );
    assert!(copied_doc.sources.iter().all(|source| {
        !std::path::Path::new(&source.filename).is_absolute()
            && copy.join(&source.filename).exists()
    }));
    assert_eq!(
        std::fs::read_to_string(copy.join("shared.fea")).unwrap(),
        "# shared Save As include\n"
    );

    let reopened = Workspace::open(&copied_designspace).expect("the copied project reopens");
    assert_eq!(reopened.font.master_names(), ["Regular", "Bold"]);
    assert_eq!(reopened.font.feature_text(), "include(../shared.fea);");
    for source in reopened.font.project.document_sources() {
        let snapshot = reopened
            .font
            .project
            .encode_ufo_source(source.id())
            .unwrap();
        assert_eq!(
            snapshot
                .lib
                .get("com.runebender.roundtrip")
                .and_then(|v| v.as_string()),
            Some("kept")
        );
        assert_eq!(snapshot.font_info.note.as_deref(), Some("save-as metadata"));
        assert_eq!(
            snapshot
                .layers
                .get("Sketch")
                .and_then(|layer| layer.get_glyph("guide"))
                .map(|glyph| glyph.width),
            Some(321.0)
        );
    }

    assert!(
        !workspace.save_as_to(&copy),
        "an existing destination is never overwritten"
    );
    std::fs::remove_dir_all(dir).expect("the fixture is removed");
}

#[test]
fn save_as_retargets_and_reopens_a_single_ufo_copy() {
    let dir = std::env::temp_dir().join(format!(
        "runebender-xilem-ufo-save-as-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the system clock is after the Unix epoch")
            .as_nanos(),
    ));
    std::fs::create_dir(&dir).expect("the fixture directory is created");
    let original = dir.join("Source.ufo");
    let mut font = norad::Font::new();
    font.features = "include(includes/shared.fea);".into();
    font.save(&original).expect("the original UFO saves");
    std::fs::create_dir(original.join("includes")).unwrap();
    std::fs::write(
        original.join("includes/shared.fea"),
        "# shared Save As include\n",
    )
    .expect("the shared feature include is written");
    let mut workspace = Workspace::open(&original).expect("the original UFO opens");
    workspace.filters.filter = "A".into();
    workspace.new_glyph();
    workspace.set_advance_from_buf("543".into());

    let copy = dir.join("copy");
    std::fs::create_dir(&copy).expect("the copy directory is created");
    assert!(workspace.save_as_to(&copy));
    let target = copy.join("Source.ufo");
    assert_eq!(workspace.font.document_source(), target);
    assert!(
        norad::Font::load(&original)
            .expect("the original remains readable")
            .get_glyph("A")
            .is_none(),
        "Save As must not modify the original UFO"
    );
    let reopened = Workspace::open(&target).expect("the copied UFO reopens");
    assert_eq!(
        reopened.font.font_snapshot().get_glyph("A").unwrap().width,
        543.0
    );
    assert_eq!(
        reopened.font.feature_text(),
        "include(includes/shared.fea);"
    );
    assert_eq!(
        std::fs::read_to_string(target.join("includes/shared.fea")).unwrap(),
        "# shared Save As include\n"
    );

    std::fs::remove_dir_all(dir).expect("the fixture is removed");
}

#[test]
fn feature_draft_blocks_master_switch_reload_and_save() {
    let (dir, designspace) = two_master_designspace("feature-draft-safety");
    let mut workspace = Workspace::open(&designspace).expect("the designspace opens");
    let original = workspace.inspector.features_buf.clone();
    workspace.edit_features(format!("{original}\n# pending review\n"));

    workspace.set_master(1);
    assert_eq!(workspace.font.active(), 0);
    assert!(workspace.note.contains("Apply or Revert"));
    workspace.reload_from_disk();
    assert!(
        workspace
            .inspector
            .features_buf
            .ends_with("# pending review\n")
    );
    assert!(workspace.note.contains("Apply or Revert"));
    assert!(!workspace.save());
    assert!(workspace.note.contains("Apply or Revert"));

    workspace.revert_features();
    workspace.set_master(1);
    assert_eq!(workspace.font.active(), 1);
    assert_eq!(
        workspace.inspector.features_buf,
        workspace.font.feature_text()
    );
    std::fs::remove_dir_all(dir).expect("the designspace fixture is removed");
}

#[test]
fn master_switch_rebuilds_all_tabs_and_keeps_undo_on_its_origin() {
    let (dir, designspace) = two_master_designspace("master-tab-undo");
    for (file, widths) in [
        ("Regular.ufo", [500.0, 600.0]),
        ("Bold.ufo", [700.0, 800.0]),
    ] {
        let path = dir.join(file);
        let mut font = norad::Font::load(&path).expect("the fixture master loads");
        for (name, width) in ["A", "B"].into_iter().zip(widths) {
            let mut glyph = norad::Glyph::new(name);
            glyph.width = width;
            font.default_layer_mut().insert_glyph(glyph);
        }
        font.save(&path)
            .expect("the populated fixture master saves");
    }

    let mut workspace = Workspace::open(&designspace).expect("the designspace opens");
    let a = workspace.font.index_of("A").unwrap();
    workspace.open_glyph(a);
    workspace.set_advance_from_buf("510".into());
    workspace.new_tab();
    let b = workspace.font.index_of("B").unwrap();
    workspace.open_glyph(b);
    workspace.set_advance_from_buf("610".into());
    let a_tab = workspace
        .tabs
        .iter()
        .position(|tab| tab.session.glyph_name == "A")
        .unwrap();
    workspace.activate_tab(a_tab);
    assert_eq!(workspace.session.advance(), 510.0);

    workspace.set_master(1);
    assert_eq!(workspace.session.glyph_name, "A");
    assert_eq!(workspace.session.advance(), 700.0);
    let b_tab = workspace
        .tabs
        .iter()
        .position(|tab| tab.session.glyph_name == "B")
        .unwrap();
    workspace.activate_tab(b_tab);
    assert_eq!(workspace.session.advance(), 800.0);
    workspace.set_advance_from_buf("820".into());
    workspace.undo_active_edit(false);
    assert_eq!(workspace.session.advance(), 800.0);

    workspace.set_master(0);
    assert_eq!(workspace.session.glyph_name, "B");
    assert_eq!(workspace.session.advance(), 610.0);
    workspace.undo_active_edit(false);
    assert_eq!(workspace.session.advance(), 600.0);
    workspace.set_master(1);
    assert_eq!(workspace.session.advance(), 800.0);

    workspace.set_master(0);
    let a_tab = workspace
        .tabs
        .iter()
        .position(|tab| tab.session.glyph_name == "A")
        .unwrap();
    workspace.activate_tab(a_tab);
    assert_eq!(workspace.session.advance(), 510.0);
    workspace.undo_active_edit(false);
    assert_eq!(workspace.session.advance(), 500.0);
    std::fs::remove_dir_all(dir).expect("the designspace fixture is removed");
}

#[test]
fn missing_active_glyph_never_parks_an_old_master_session() {
    let (dir, designspace) = two_master_designspace("master-missing-active");
    for (file, glyphs) in [
        ("Regular.ufo", [("A", 500.0), ("B", 600.0)]),
        ("Bold.ufo", [("B", 800.0), ("C", 900.0)]),
    ] {
        let path = dir.join(file);
        let mut font = norad::Font::load(&path).expect("the fixture master loads");
        for (name, width) in glyphs {
            let mut glyph = norad::Glyph::new(name);
            glyph.width = width;
            font.default_layer_mut().insert_glyph(glyph);
        }
        font.save(&path).expect("the fixture master saves");
    }

    let mut workspace = Workspace::open(&designspace).expect("the designspace opens");
    workspace.open_glyph(workspace.font.index_of("A").unwrap());
    workspace.new_tab();
    workspace.open_glyph(workspace.font.index_of("B").unwrap());
    workspace.activate_tab(0);
    assert_eq!(workspace.session.glyph_name, "A");

    workspace.set_master(1);
    assert!(matches!(workspace.mode, Mode::Overview));
    assert_eq!(workspace.tabs.len(), 1);
    assert_eq!(workspace.tabs[0].session.glyph_name, "B");
    assert_eq!(workspace.tabs[0].session.advance(), 800.0);
    assert_eq!(workspace.session.glyph_name, "B");
    assert_eq!(workspace.session.advance(), 800.0);

    workspace.set_master(0);
    assert_eq!(workspace.tabs.len(), 1);
    assert_eq!(workspace.tabs[0].session.glyph_name, "B");
    assert_eq!(workspace.tabs[0].session.advance(), 600.0);
    workspace.activate_tab(0);
    assert!(matches!(workspace.mode, Mode::Editor(_)));
    assert_eq!(workspace.session.glyph_name, "B");
    assert_eq!(workspace.session.advance(), 600.0);

    std::fs::remove_dir_all(dir).expect("the fixture is removed");
}

#[test]
fn save_reopen_keeps_a_new_glyph_in_every_master() {
    let (dir, designspace) = two_master_designspace("designspace-save");
    let mut workspace = Workspace::open(&designspace).expect("the designspace opens");
    workspace.filters.filter = "A".into();
    workspace.new_glyph();
    assert!(workspace.modified);
    assert!(workspace.save());

    let mut reopened = Workspace::open(&designspace).expect("the saved designspace reopens");
    assert!(reopened.font.index_of("A").is_some());
    reopened.set_master(1);
    assert!(reopened.font.index_of("A").is_some());
    std::fs::remove_dir_all(dir).expect("the designspace fixture is removed");
}

#[test]
fn component_add_move_undo_and_save_reopen() {
    let path = std::env::temp_dir().join(format!(
        "runebender-xilem-components-{}-{}.ufo",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the system clock is after the Unix epoch")
            .as_nanos(),
    ));
    let mut font = norad::Font::new();
    let mut base = norad::Glyph::new("base");
    base.contours.push(norad::Contour::new(
        [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)]
            .into_iter()
            .map(|(x, y)| norad::ContourPoint::new(x, y, norad::PointType::Line, false, None, None))
            .collect(),
        None,
    ));
    font.default_layer_mut().insert_glyph(base);
    font.default_layer_mut()
        .insert_glyph(norad::Glyph::new("target"));
    font.save(&path).expect("the component fixture saves");

    let mut workspace = Workspace::open(&path).expect("the component fixture opens");
    let target = workspace.font.index_of("target").unwrap();
    workspace.open_glyph(target);
    workspace.inspector.component_base_buf = "missing".into();
    workspace.command_add_component();
    assert!(projected_glyph(&workspace.session).components.is_empty());
    assert!(workspace.history_step_count(false) == 0);
    workspace.inspector.component_base_buf = "target".into();
    workspace.command_add_component();
    assert!(projected_glyph(&workspace.session).components.is_empty());
    assert!(workspace.history_step_count(false) == 0);
    workspace.inspector.component_base_buf = "base".into();
    workspace.command_add_component();
    assert_eq!(projected_glyph(&workspace.session).components.len(), 1);
    assert_eq!(workspace.session.selected_component_aligned(), Some(true));
    workspace.command_toggle_component_alignment();
    assert_eq!(workspace.session.selected_component_aligned(), Some(false));
    workspace.apply_op(|session| session.nudge(30.0, 40.0));
    assert_eq!(
        projected_glyph(&workspace.session).components[0]
            .transform
            .x_offset,
        30.0
    );
    workspace.undo_active_edit(false);
    assert_eq!(
        projected_glyph(&workspace.session).components[0]
            .transform
            .x_offset,
        0.0
    );
    workspace.undo_active_edit(false);
    assert_eq!(workspace.session.selected_component_aligned(), Some(true));
    workspace.undo_active_edit(false);
    assert!(projected_glyph(&workspace.session).components.is_empty());
    workspace.undo_active_edit(true);
    assert_eq!(projected_glyph(&workspace.session).components.len(), 1);
    workspace.undo_active_edit(true);
    assert_eq!(workspace.session.selected_component_aligned(), Some(false));
    workspace.undo_active_edit(true);
    assert_eq!(
        projected_glyph(&workspace.session).components[0]
            .transform
            .y_offset,
        40.0
    );
    assert!(workspace.save());

    let reopened = Workspace::open(&path).expect("the edited component fixture reopens");
    let reopened_font = reopened.font.font_snapshot();
    let component = &reopened_font.get_glyph("target").unwrap().components[0];
    assert_eq!(component.base.as_str(), "base");
    assert_eq!(component.transform.x_offset, 30.0);
    assert_eq!(component.transform.y_offset, 40.0);
    std::fs::remove_dir_all(path).expect("the component fixture is removed");
}

#[test]
fn component_selection_cancel_duplicate_and_delete_keep_stable_identity() {
    let path = std::env::temp_dir().join(format!(
        "runebender-xilem-component-selection-{}-{}.ufo",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the system clock is after the Unix epoch")
            .as_nanos(),
    ));
    let mut font = norad::Font::new();
    let mut base = norad::Glyph::new("base");
    base.contours.push(norad::Contour::new(
        [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)]
            .into_iter()
            .map(|(x, y)| norad::ContourPoint::new(x, y, norad::PointType::Line, false, None, None))
            .collect(),
        None,
    ));
    font.default_layer_mut().insert_glyph(base);
    let mut target = norad::Glyph::new("target");
    target.components.push(norad::Component::new(
        norad::Name::new("base").unwrap(),
        norad::AffineTransform::default(),
        None,
    ));
    font.default_layer_mut().insert_glyph(target);
    font.save(&path).expect("the component fixture saves");

    let mut workspace = Workspace::open(&path).expect("the component fixture opens");
    let target = workspace.font.index_of("target").unwrap();
    workspace.open_glyph(target);
    let component = workspace
        .session
        .component_at(Point::new(50.0, 50.0))
        .expect("the component is hit-testable");
    assert!(Arc::make_mut(&mut workspace.session).select_component_id(component));
    assert!(!Arc::make_mut(&mut workspace.session).drag_component_by(10.0, 0.0));
    assert!(workspace.session.pending_canonical.is_none());

    workspace.command_toggle_component_alignment();
    assert_eq!(workspace.session.selected_component, Some(component));
    assert_eq!(
        workspace.session.component_at(Point::new(50.0, 50.0)),
        Some(component),
        "canonical reload rebuilds the hit-test cache without changing identity"
    );

    let mut cancelled = (*workspace.session).clone();
    assert!(cancelled.drag_component_by(10.0, 5.0));
    cancelled.cancel_component_drag();
    assert!(cancelled.pending_canonical.is_none());
    assert_eq!(
        cancelled.component_at(Point::new(50.0, 50.0)),
        Some(component)
    );
    assert_eq!(
        projected_glyph(&cancelled).components[0].transform,
        norad::AffineTransform::default()
    );
    assert_eq!(
        workspace.sync_session_from(&mut cancelled),
        crate::application::controller::session::SessionSyncOutcome::Unchanged
    );

    workspace.apply_op(|session| session.duplicate());
    let duplicate = workspace
        .session
        .selected_component
        .expect("the duplicate is selected by stable identity");
    assert_ne!(duplicate, component);
    assert!(workspace.session.component_selected(1));
    assert_eq!(projected_glyph(&workspace.session).components.len(), 2);

    workspace.apply_op(|session| session.delete_selected());
    assert_eq!(projected_glyph(&workspace.session).components.len(), 1);
    assert_eq!(workspace.session.selected_component, None);

    workspace.undo_open_glyph(false);
    assert_eq!(workspace.session.selected_component, Some(duplicate));
    assert_eq!(projected_glyph(&workspace.session).components.len(), 2);
    workspace.undo_open_glyph(false);
    assert_eq!(workspace.session.selected_component, Some(component));
    assert_eq!(projected_glyph(&workspace.session).components.len(), 1);
    workspace.undo_open_glyph(true);
    assert_eq!(workspace.session.selected_component, Some(duplicate));
    assert_eq!(projected_glyph(&workspace.session).components.len(), 2);
    workspace.undo_open_glyph(true);
    assert_eq!(workspace.session.selected_component, None);
    assert_eq!(projected_glyph(&workspace.session).components.len(), 1);

    std::fs::remove_dir_all(path).expect("the component fixture is removed");
}

#[test]
fn moving_an_anchor_realigns_a_locked_mark_component() {
    let path = std::env::temp_dir().join(format!(
        "runebender-xilem-attachment-{}-{}.ufo",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the system clock is after the Unix epoch")
            .as_nanos(),
    ));
    let mut font = norad::Font::new();
    let mut mark = norad::Glyph::new("mark");
    mark.anchors.push(norad::Anchor::new(
        20.0,
        30.0,
        norad::Name::new("_top").ok(),
        None,
        None,
    ));
    font.default_layer_mut().insert_glyph(mark);
    let mut target = norad::Glyph::new("target");
    target.anchors.push(norad::Anchor::new(
        300.0,
        500.0,
        norad::Name::new("top").ok(),
        None,
        None,
    ));
    let mut component = norad::Component::new(
        norad::Name::new("mark").unwrap(),
        norad::AffineTransform::default(),
        None,
    );
    let mut lib = component.lib().cloned().unwrap_or_default();
    let mut alignment =
        runebender::font::model::glyph_metadata::ComponentAlignment::take_from_lib(&mut lib);
    assert!(alignment.set_disabled(true));
    alignment.write_to_lib(&mut lib);
    component.replace_lib(lib);
    target.components.push(component);
    font.default_layer_mut().insert_glyph(target);
    font.save(&path).expect("the attachment fixture saves");

    let mut workspace = Workspace::open(&path).expect("the attachment fixture opens");
    let target = workspace.font.index_of("target").unwrap();
    workspace.open_glyph(target);
    assert!(Arc::make_mut(&mut workspace.session).select_component(0));
    assert_eq!(workspace.session.selected_component_aligned(), Some(false));
    workspace.command_toggle_component_alignment();
    assert_eq!(workspace.session.selected_component_aligned(), Some(true));
    let glyph = projected_glyph(&workspace.session);
    assert_eq!(glyph.components[0].transform.x_offset, 280.0);
    assert_eq!(glyph.components[0].transform.y_offset, 470.0);
    workspace.apply_op(|session| {
        let anchor = session.anchor_id_at(0).expect("canonical anchor identity");
        session.selected_anchors = std::collections::HashSet::from([anchor]);
        session.begin_point_drag();
        session.drag_points_to((100.0, 100.0), false);
        session.end_point_drag();
        true
    });
    let glyph = projected_glyph(&workspace.session);
    let component = &glyph.components[0];
    assert_eq!(component.transform.x_offset, 380.0);
    assert_eq!(component.transform.y_offset, 570.0);
    workspace.undo_active_edit(false);
    let glyph = projected_glyph(&workspace.session);
    let component = &glyph.components[0];
    assert_eq!(component.transform.x_offset, 280.0);
    assert_eq!(component.transform.y_offset, 470.0);
    workspace.undo_active_edit(false);
    let glyph = projected_glyph(&workspace.session);
    let component = &glyph.components[0];
    assert_eq!(component.transform.x_offset, 0.0);
    assert_eq!(component.transform.y_offset, 0.0);
    let mut lib = component.lib().cloned().unwrap_or_default();
    assert!(
        runebender::font::model::glyph_metadata::ComponentAlignment::take_from_lib(&mut lib,)
            .is_disabled()
    );
    std::fs::remove_dir_all(path).expect("the attachment fixture is removed");
}

#[test]
fn save_reopen_keeps_kerning_groups_in_every_master() {
    let (dir, designspace) = two_master_designspace("designspace-kerning");
    let mut workspace = Workspace::open(&designspace).expect("the designspace opens");
    workspace.filters.filter = "A".into();
    workspace.new_glyph();
    workspace.set_kern_group(true, "A".into());
    assert!(workspace.save());

    let mut reopened = Workspace::open(&designspace).expect("the saved designspace reopens");
    assert_eq!(reopened.font.kern_group("A", true), "public.kern1.A");
    reopened.set_master(1);
    assert_eq!(reopened.font.kern_group("A", true), "public.kern1.A");
    std::fs::remove_dir_all(dir).expect("the designspace fixture is removed");
}

#[test]
fn untitled_save_cancellation_failure_and_success_preserve_the_document() {
    let mut workspace = Workspace::untitled().unwrap();
    let logical_source = workspace.font.source().to_path_buf();
    let directory = logical_source.parent().unwrap().with_extension("save-test");
    std::fs::create_dir(&directory).unwrap();
    let index = workspace.font.index_of("A").unwrap();
    workspace.open_glyph(index);
    workspace.set_advance_from_buf("710".into());
    assert!(workspace.modified);
    assert!(!workspace.save_as_selected(None));
    assert!(workspace.untitled && workspace.modified);
    assert!(!logical_source.exists());
    // A colliding destination must not clear the edit or retarget the source.
    std::fs::create_dir(directory.join("Untitled.ufo")).unwrap();
    assert!(!workspace.save_as_selected(Some(&directory)));
    assert_eq!(workspace.font.source(), logical_source);
    assert!(workspace.untitled && workspace.modified);
    std::fs::remove_dir(directory.join("Untitled.ufo")).unwrap();
    assert!(workspace.save_as_selected(Some(&directory)));
    assert!(!workspace.untitled && !workspace.modified);
    assert_eq!(workspace.font.source(), directory.join("Untitled.ufo"));
    assert!(!logical_source.exists());
    let reopened = Workspace::open(workspace.font.source()).unwrap();
    assert_eq!(reopened.font.glyphs.len(), 324);
    assert_eq!(
        reopened.font.glyphs[reopened.font.index_of("A").unwrap()].advance,
        710.0
    );
    // Later Save writes the chosen location without another picker.
    workspace.set_advance_from_buf("720".into());
    assert!(workspace.save());
    let reopened = Workspace::open(workspace.font.source()).unwrap();
    assert_eq!(
        reopened.font.glyphs[reopened.font.index_of("A").unwrap()].advance,
        720.0
    );
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn new_font_keeps_a_dirty_document_open() {
    let path = std::env::temp_dir().join(format!(
        "runebender-xilem-new-dirty-{}-{}.ufo",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the system clock is after the Unix epoch")
            .as_nanos(),
    ));
    norad::Font::new()
        .save(&path)
        .expect("the empty UFO fixture saves");
    let mut workspace = Workspace::open(&path).expect("the fixture opens");
    let source = workspace.font.source().to_path_buf();
    workspace.modified = true;

    workspace.new_font();

    assert_eq!(workspace.font.source(), source);
    assert!(workspace.modified);
    assert_eq!(
        workspace.note,
        "Save or discard changes before creating a new font"
    );
    std::fs::remove_dir_all(path).expect("the empty UFO fixture is removed");
}

#[test]
fn new_font_replaces_a_clean_workspace_with_a_canonical_project() {
    let directory = std::env::temp_dir().join(format!(
        "runebender-xilem-new-canonical-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the system clock is after the Unix epoch")
            .as_nanos(),
    ));
    std::fs::create_dir(&directory).expect("the fixture directory is created");
    let original = directory.join("Original.ufo");
    norad::Font::new()
        .save(&original)
        .expect("the original fixture saves");
    let mut workspace = Workspace::open(&original).expect("the original fixture opens");

    workspace.new_font();

    assert!(workspace.untitled);
    assert!(!workspace.modified);
    assert!(!directory.join("Untitled.ufo").exists());
    assert_eq!(workspace.font.project.glyph_names().count(), 324);
    let source = workspace.font.project.source_id(0).unwrap();
    let layer = workspace
        .font
        .project
        .document_source(source)
        .unwrap()
        .default_layer();
    assert_eq!(
        workspace
            .font
            .project
            .document_layer("space", &layer)
            .unwrap()
            .width(),
        260.0
    );
    assert!(!workspace.font.source().exists());
    std::fs::remove_dir_all(directory).expect("the fixture directory is removed");
}

#[test]
fn save_reports_failure_for_an_unwritable_source() {
    let project = runebender::font::project::Project::from_source(
        runebender::font::project::SourceInput::from_font(
            norad::Font::new(),
            "/dev/null/runebender-test.ufo".into(),
        ),
    )
    .expect("valid source fixture");
    let mut workspace = Workspace::from_model(FontModel::from_project(project))
        .expect("the in-memory fixture opens");
    workspace.modified = true;

    assert!(!workspace.save());
    assert!(workspace.modified, "a failed save must remain dirty");
    assert!(workspace.note.starts_with("Save failed:"));
}

#[test]
fn view_menu_commands_update_reference_masters_and_sample_text() {
    let (dir, designspace) = two_master_designspace("view-menu");
    let mut workspace = Workspace::open(&designspace).expect("the designspace opens");
    workspace.filters.filter = "A".into();
    workspace.new_glyph();

    workspace.dispatch(crate::application::command::AppAction::ShowAllMasters);
    assert!(workspace.show_all_masters);
    assert_eq!(workspace.reference_layers.len(), 1);
    assert!(
        !workspace
            .reference_layers
            .contains(&workspace.font.active())
    );

    workspace.set_master(1);
    assert!(
        !workspace
            .reference_layers
            .contains(&workspace.font.active())
    );
    workspace.dispatch(crate::application::command::AppAction::NextSampleString);
    assert_eq!(workspace.sample_index, 1);
    assert_eq!(workspace.preview.preview_text, "nnonoonoo");
    workspace.dispatch(crate::application::command::AppAction::PreviousSampleString);
    assert_eq!(workspace.sample_index, 0);
    assert_eq!(workspace.preview.preview_text, "HHOHOHOO");

    workspace.dispatch(crate::application::command::AppAction::GridLines);
    assert!(workspace.view.grid_lines);
    workspace.dispatch(crate::application::command::AppAction::GridDots);
    assert!(!workspace.view.grid_lines);
    workspace.dispatch(crate::application::command::AppAction::MeasureSizes);
    workspace.dispatch(crate::application::command::AppAction::MeasureSpans);
    assert!(workspace.view.sizes && workspace.view.spans);
    workspace.dispatch(crate::application::command::AppAction::MeasureAllOff);
    assert!(!workspace.view.sizes && !workspace.view.spans);

    std::fs::remove_dir_all(dir).expect("the designspace fixture is removed");
}

#[cfg(feature = "integration-fonts")]
#[test]
fn compiled_axis_drag_keeps_large_grid_cells_and_updates_the_location() {
    let path = crate::integration_fonts::dir().join("VirtuaGrotesk.designspace");
    let mut workspace = Workspace::open(&path).unwrap();
    let cells = workspace.cells.clone();
    workspace.set_axis(0, 500.0);
    let first = workspace.axis_preview.compiled.clone().unwrap();
    workspace.set_axis(0, 600.0);
    let second = workspace.axis_preview.compiled.as_ref().unwrap();
    assert_ne!(first.coords, second.coords);
    assert!(Arc::ptr_eq(&cells, &workspace.cells));
    assert!(!workspace.axis_preview.pending_visible);
    workspace.set_axis(0, 400.0);
    assert!(workspace.axis_preview.compiled.is_none());
}

#[test]
fn axis_drag_coalesces_and_commit_renders_exact_final_location() {
    let (dir, designspace) = two_master_designspace("axis-coalesce");
    let make_box_font = |x_max: f64| {
        let mut font = norad::Font::new();
        let mut glyph = norad::Glyph::new("A");
        glyph.width = 600.0;
        let pts = vec![
            norad::ContourPoint::new(0.0, 0.0, norad::PointType::Line, false, None, None),
            norad::ContourPoint::new(x_max, 0.0, norad::PointType::Line, false, None, None),
            norad::ContourPoint::new(x_max, 700.0, norad::PointType::Line, false, None, None),
            norad::ContourPoint::new(0.0, 700.0, norad::PointType::Line, false, None, None),
        ];
        glyph.contours.push(norad::Contour::new(pts, None));
        font.default_layer_mut().insert_glyph(glyph);
        font
    };
    make_box_font(100.0)
        .save(dir.join("Regular.ufo"))
        .expect("regular saves");
    make_box_font(300.0)
        .save(dir.join("Bold.ufo"))
        .expect("bold saves");

    let mut workspace = Workspace::open(&designspace).expect("the designspace opens");
    let regular_outline = workspace.cells[0].outline.clone();

    // First scrub event refreshes visible glyphs and arms the coalescing window.
    workspace.set_axis_pair(0, 480.0, None, false);
    assert_eq!(workspace.axis_values[0], 480.0);
    assert!(!workspace.axis_preview.pending_visible);

    // A second scrub event immediately inside the coalescing window updates axis values
    // and preview_location right away, but defers heavy outline work.
    workspace.set_axis_pair(0, 520.0, None, false);
    assert_eq!(workspace.axis_values[0], 520.0);
    assert!(workspace.axis_preview.pending_visible);

    // Releasing the drag (`commit = true`) bypasses coalescing and renders the exact
    // final location synchronously into the visible glyph cell.
    workspace.set_axis_pair(0, 610.0, None, true);
    assert_eq!(workspace.axis_values[0], 610.0);
    assert!(!workspace.axis_preview.pending_visible);
    let expected = workspace
        .font
        .project
        .interpolated_outline_at(
            &workspace.cells[0].name,
            workspace.font.project.preview_location(),
        )
        .expect("interpolated outline at final release location");
    assert_eq!(
        kurbo::Shape::bounding_box(&*workspace.cells[0].outline),
        kurbo::Shape::bounding_box(&expected),
    );
    assert_ne!(
        kurbo::Shape::bounding_box(&*workspace.cells[0].outline),
        kurbo::Shape::bounding_box(&*regular_outline),
    );

    std::fs::remove_dir_all(dir).expect("the designspace fixture is removed");
}
