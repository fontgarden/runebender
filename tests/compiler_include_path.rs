// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Compiler feature includes resolve from the loaded source, not the process directory.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use norad::{Font, Glyph};
use runebender::font::persistence::memory::designspace_from_str;
use runebender::font::project::{Project, SourceInput};

static NEXT_FIXTURE: AtomicUsize = AtomicUsize::new(0);

struct Fixture {
    project: Project,
    root: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn fixture() -> Fixture {
    let root = std::env::temp_dir().join(format!(
        "runebender-compiler-include-{}-{}",
        std::process::id(),
        NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&root).unwrap();
    for (filename, bold) in [("Regular.ufo", false), ("Bold.ufo", true)] {
        let mut font = Font::new();
        font.font_info.family_name = Some("Include Fixture".into());
        font.font_info.style_name = Some(if bold { "Bold" } else { "Regular" }.into());
        font.font_info.units_per_em = Some(1000_u32.into());
        for (name, codepoint) in [(".notdef", None), ("A", Some('A')), ("V", Some('V'))] {
            let mut glyph = Glyph::new(name);
            glyph.width = if bold { 800.0 } else { 500.0 };
            if let Some(codepoint) = codepoint {
                glyph.codepoints.insert(codepoint);
            }
            font.default_layer_mut().insert_glyph(glyph);
        }
        font.features = "include(../shared.fea);".into();
        font.save(root.join(filename)).unwrap();
    }
    std::fs::write(
        root.join("shared.fea"),
        "feature kern { pos A V -50; } kern;",
    )
    .unwrap();
    let document = designspace_from_str(
        r#"<designspace format="5.0">
          <axes><axis tag="wght" name="Weight" minimum="400" default="400" maximum="900"/></axes>
          <sources>
            <source filename="Regular.ufo" name="regular"><location><dimension name="Weight" xvalue="400"/></location></source>
            <source filename="Bold.ufo" name="bold"><location><dimension name="Weight" xvalue="900"/></location></source>
          </sources>
        </designspace>"#,
    )
    .unwrap();
    let project = Project::from_designspace(document, |filename| {
        SourceInput::load(&root.join(filename)).map_err(|error| error.to_string())
    })
    .unwrap();
    Fixture { project, root }
}

#[test]
fn snapshot_does_not_need_the_resolved_designspace_source_path_after_capture() {
    let fixture = fixture();
    let snapshot = fixture.project.babelfont_snapshot().unwrap();
    assert!(snapshot.source.is_none());
    std::fs::remove_file(fixture.root.join("shared.fea")).unwrap();
    runebender::font::compiler::CompiledFont::build(snapshot).unwrap();
}

#[test]
fn canonical_compilation_resolves_a_relative_feature_include() {
    let fixture = fixture();
    fixture.project.compile().unwrap();
}

#[test]
fn standalone_ufo_confines_includes_for_proofs_compilation_watching_and_save_as() {
    let fixture = fixture();
    let ufo = fixture.root.join("Regular.ufo");
    let shared = fixture.root.join("shared.fea");
    std::fs::write(&shared, "# private fixture marker").unwrap();
    let copy = fixture.root.join("copy");
    std::fs::create_dir(&copy).unwrap();
    let includes = vec![
        shared,
        PathBuf::from("../shared.fea"),
        PathBuf::from("../../secret.fea"),
    ];
    #[cfg(unix)]
    let includes = {
        let mut includes = includes;
        std::os::unix::fs::symlink(fixture.root.join("shared.fea"), ufo.join("linked.fea"))
            .unwrap();
        includes.push(PathBuf::from("linked.fea"));
        includes
    };
    for raw in includes {
        let mut font = Font::new();
        font.default_layer_mut().insert_glyph(Glyph::new("A"));
        font.features = format!("include({});", raw.display());
        let mut project = Project::from_source(SourceInput::from_font(font, ufo.clone())).unwrap();
        for error in [
            project.feature_dependency_paths().unwrap_err(),
            project.compile().unwrap_err().to_string(),
            runebender::font::compiler::proof::capture(&project)
                .unwrap_err()
                .to_string(),
            project.save_as(&copy).unwrap_err().to_string(),
        ] {
            assert!(error.contains("feature include"), "{error}");
            assert!(!error.contains("private fixture marker"), "{error}");
        }
        assert_eq!(std::fs::read_dir(&copy).unwrap().count(), 0);
    }
}

#[test]
fn includes_are_bounded_before_compilation() {
    let fixture = fixture();
    let ufo = fixture.root.join("Regular.ufo");
    let mut font = Font::new();
    font.features = "include(0.fea);".into();
    let project = Project::from_source(SourceInput::from_font(font, ufo.clone())).unwrap();
    for index in 0..17 {
        std::fs::write(
            ufo.join(format!("{index}.fea")),
            format!("include({}.fea);", index + 1),
        )
        .unwrap();
    }
    std::fs::write(ufo.join("17.fea"), "# leaf").unwrap();
    assert!(
        project
            .feature_dependency_paths()
            .unwrap_err()
            .contains("depth limit")
    );
    std::fs::write(ufo.join("0.fea"), "include(0.fea);").unwrap();
    assert!(
        project
            .feature_dependency_paths()
            .unwrap_err()
            .contains("cyclical")
    );
    // Charge both expansions even when they use the same captured source.
    std::fs::write(ufo.join("0.fea"), "include(leaf.fea); include(leaf.fea);").unwrap();
    std::fs::write(
        ufo.join("leaf.fea"),
        format!("#{}", "x".repeat(4 * 1024 * 1024)),
    )
    .unwrap();
    assert!(
        project
            .feature_dependency_paths()
            .unwrap_err()
            .contains("byte limit")
    );
}

#[cfg(unix)]
#[test]
fn a_designspace_opened_through_an_ancestor_alias_resolves_canonical_sources() {
    let fixture = fixture();
    let family = fixture.root.join("family");
    std::fs::create_dir(&family).unwrap();
    for name in ["Regular.ufo", "shared.fea"] {
        std::fs::rename(fixture.root.join(name), family.join(name)).unwrap();
    }
    std::fs::write(family.join("Family.designspace"), r#"<designspace format="5.0"><axes><axis name="Weight" tag="wght" minimum="0" default="0" maximum="1"/></axes><sources><source filename="Regular.ufo"><location><dimension name="Weight" xvalue="0"/></location></source></sources></designspace>"#).unwrap();
    let alias = fixture.root.join("alias");
    std::os::unix::fs::symlink(&fixture.root, &alias).unwrap();
    let project = Project::load(&alias.join("family/Family.designspace")).unwrap();
    assert_eq!(
        project.feature_dependency_paths().unwrap(),
        [std::fs::canonicalize(family.join("shared.fea")).unwrap()]
    );
}
