// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! End-to-end contracts for canonical glyph layers and UFO/Designspace projections.

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use kurbo::Shape as _;
use norad::{Anchor, Component, Contour, ContourPoint, Font, Glyph, Name, PointType};
use runebender::font::canonical_metadata::{KerningParticipant, KerningSide};
use runebender::font::history::{HistoryDirection, HistoryReplayError};
use runebender::font::model::glyph_metadata::OpenTypeGlyphCategory;
use runebender::font::persistence::memory::designspace_from_str;
use runebender::font::project::{
    DocumentEditOutcome, DocumentHistoryError, DocumentHistoryReplayOutcome,
    DocumentSourceMetadataHistoryError, Project, SourceInput,
};
use runebender::font::var_model::Location;
use runebender::font::variable::{GlyphLayerAddress, LayerId, SourceId};
use runebender::font::{DocumentEditError as EditError, LayerEditDraft, LayerPointType};

const DESIGNSPACE: &str = include_str!("fixtures/variable/TwoAxes.designspace");

struct Scratch(PathBuf);

fn commit_layer_edit(
    project: &mut Project,
    glyph: &str,
    layer: &LayerId,
    edit: impl FnOnce(&mut LayerEditDraft) -> Result<(), EditError>,
) -> bool {
    let address = GlyphLayerAddress {
        glyph: glyph.to_owned(),
        layer: layer.clone(),
    };
    let mut transaction = project
        .begin_document_layer_transaction(&address)
        .expect("the fixture layer exists");
    edit(transaction.draft_mut()).expect("the fixture edit is valid");
    matches!(
        project.commit_document_layer_transaction(transaction),
        Ok(DocumentEditOutcome::Changed { .. })
    )
}

fn replay_layer_edit(project: &mut Project, glyph: &str, layer: &LayerId, redo: bool) -> bool {
    let address = GlyphLayerAddress {
        glyph: glyph.to_owned(),
        layer: layer.clone(),
    };
    matches!(
        project.replay_document_layer_history(
            &address,
            if redo {
                HistoryDirection::Redo
            } else {
                HistoryDirection::Undo
            },
        ),
        Ok(DocumentHistoryReplayOutcome::Changed { .. })
    )
}

fn codec_glyph_path(font: &Font, glyph: &Glyph) -> kurbo::BezPath {
    let mut font = font.clone();
    font.default_layer_mut().insert_glyph(glyph.clone());
    let project = Project::from_source(SourceInput::from_font(font, PathBuf::from("Codec.ufo")))
        .expect("valid source fixture");
    let layer = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let view = project
        .document_layer(glyph.name().as_str(), &layer)
        .unwrap();
    runebender::outline::glyph_paths::canonical_layer_to_bezpath(
        view,
        |name| project.document_layer(name, &layer),
        |name| {
            project
                .document_glyph(name)
                .map(|glyph| glyph.layer_ids().filter_map(|id| glyph.layer(id)).collect())
                .unwrap_or_default()
        },
    )
    .unwrap_or_else(|_| runebender::outline::glyph_paths::ordinary_layer_contours_to_bezpath(view))
}

fn codec_contours_path(glyph: &Glyph) -> kurbo::BezPath {
    let mut font = Font::new();
    font.default_layer_mut().insert_glyph(glyph.clone());
    let project = Project::from_source(SourceInput::from_font(font, PathBuf::from("Codec.ufo")))
        .expect("valid source fixture");
    let layer = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    runebender::outline::glyph_paths::ordinary_layer_contours_to_bezpath(
        project
            .document_layer(glyph.name().as_str(), &layer)
            .unwrap(),
    )
}

fn codec_contour_path(contour: &Contour) -> kurbo::BezPath {
    let mut glyph = Glyph::new("contour");
    glyph.contours.push(contour.clone());
    codec_contours_path(&glyph)
}

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "runebender-variable-{}-{}",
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

fn glyph(name: &str, x: f64) -> Glyph {
    let mut glyph = Glyph::new(name);
    glyph.width = 600.123_456_789 + x;
    glyph.height = 1000.0 + x;
    glyph.note = Some(format!("source {x}"));
    glyph.image = Some(
        norad::Image::new(
            "reference.png".into(),
            None,
            norad::AffineTransform::default(),
        )
        .unwrap(),
    );
    glyph.contours.push(Contour::new(
        vec![
            ContourPoint::new(
                x,
                0.0,
                PointType::Move,
                false,
                None,
                Some(norad::Identifier::new("start").unwrap()),
            ),
            ContourPoint::new(x + 50.0, 100.0, PointType::Line, false, None, None),
        ],
        None,
    ));
    glyph.anchors.push(Anchor::new(
        x + 100.0,
        800.0 + x,
        Some(Name::new("top").unwrap()),
        None,
        None,
    ));
    glyph
}

fn assert_glyph_content_eq(actual: &Glyph, expected: &Glyph) {
    let mut expected = expected.clone();
    for (expected, actual) in expected.guidelines.iter_mut().zip(&actual.guidelines) {
        if let Some(identifier) = actual.identifier().cloned() {
            expected.replace_identifier(identifier);
        }
    }
    for (expected, actual) in expected.anchors.iter_mut().zip(&actual.anchors) {
        if let Some(identifier) = actual.identifier().cloned() {
            expected.replace_identifier(identifier);
        }
    }
    for (expected, actual) in expected.components.iter_mut().zip(&actual.components) {
        if let Some(identifier) = actual.identifier().cloned() {
            expected.replace_identifier(identifier);
        }
    }
    for (expected, actual) in expected.contours.iter_mut().zip(&actual.contours) {
        if let Some(identifier) = actual.identifier().cloned() {
            expected.replace_identifier(identifier);
        }
        for (expected, actual) in expected.points.iter_mut().zip(&actual.points) {
            if let Some(identifier) = actual.identifier().cloned() {
                expected.replace_identifier(identifier);
            }
        }
    }
    assert_eq!(
        actual, &expected,
        "glyph semantics changed with fresh identities"
    );
}

fn fixture() -> (Scratch, Project) {
    let scratch = Scratch::new();
    let doc = designspace_from_str(DESIGNSPACE).unwrap();
    let mut project = Project::from_designspace(doc, |filename| {
        let x = match filename {
            "Regular.ufo" => 0.0,
            "Heavy.ufo" => 100.0,
            "Wide.ufo" => 50.0,
            _ => 200.0,
        };
        let mut font = Font::new();
        font.font_info.family_name = Some("Variable Fixture".into());
        font.font_info.note = Some("preserve font metadata".into());
        font.lib
            .insert("vendor.private".into(), plist::Value::Data(vec![0, 1, 255]));
        font.features = "feature liga { sub A B by C; } liga;\n".into();
        font.groups.insert(
            Name::new("public.kern1.A").unwrap(),
            vec![Name::new("A").unwrap()],
        );
        font.kerning
            .entry(Name::new("public.kern1.A").unwrap())
            .or_default()
            .insert(Name::new("B").unwrap(), -80.5 - x);
        font.data
            .insert("private.bin".into(), vec![1, 7, 19])
            .unwrap();
        font.images
            .insert(
                "reference.png".into(),
                include_bytes!("fixtures/variable/reference.png").to_vec(),
            )
            .unwrap();
        for name in ["A", "B"] {
            font.default_layer_mut().insert_glyph(glyph(name, x));
        }
        let mut composite = glyph("C", x);
        composite.contours.clear();
        composite.components.push(Component::new(
            Name::new("B").unwrap(),
            norad::AffineTransform {
                x_offset: x,
                y_offset: x * 2.0,
                ..Default::default()
            },
            None,
        ));
        font.default_layer_mut().insert_glyph(composite);
        if filename == "Regular.ufo" {
            let layer = font.layers.new_layer("intermediate").unwrap();
            layer.lib.insert(
                "vendor.layer".into(),
                plist::Value::String("preserve".into()),
            );
            layer.insert_glyph(glyph("A", 80.0));
            font.layers
                .new_layer("sketch")
                .unwrap()
                .insert_glyph(glyph("onlySketch", 999.0));
        }
        Ok(SourceInput::from_font(font, scratch.0.join(filename)))
    })
    .unwrap();
    project.export_source = Some(scratch.0.join("Font.designspace"));
    project.ds_dirty = true;
    (scratch, project)
}

fn object_lib(owner: &str) -> plist::Dictionary {
    let mut lib = plist::Dictionary::new();
    lib.insert("com.example.unknown".into(), owner.into());
    lib
}

fn adversarial_glyph(name: &str, width: f64, offset: f64) -> Glyph {
    let identifier = |kind: &str, index: usize| {
        norad::Identifier::new(&format!("{name}.{kind}.{index}")).unwrap()
    };
    let mut glyph = Glyph::new(name);
    glyph.width = width;
    glyph.height = 1_000.123_456_789 + offset;
    glyph.note = Some(format!("exact payload {name}"));
    glyph.lib.insert(
        "com.example.unknownGlyphData".into(),
        plist::Value::Array(vec![1_i64.into(), 2_i64.into(), 3_i64.into()]),
    );
    glyph.image = Some(
        norad::Image::new(
            "reference.png".into(),
            Some(norad::Color::new(0.1, 0.2, 0.3, 0.4).unwrap()),
            norad::AffineTransform {
                x_scale: 0.987_654_321,
                xy_scale: 0.123_456_789,
                yx_scale: -0.234_567_891,
                y_scale: 1.012_345_678,
                x_offset: 12.345_678_9 + offset,
                y_offset: -98.765_432_1,
            },
        )
        .unwrap(),
    );
    let mut guideline = norad::Guideline::new(
        norad::Line::Angle {
            x: 20.123_456_789 + offset,
            y: 30.987_654_321,
            degrees: 12.345_678_9,
        },
        Some(Name::new("slant reference").unwrap()),
        Some(norad::Color::new(0.8, 0.1, 0.2, 0.7).unwrap()),
        Some(identifier("guideline", 0)),
    );
    guideline.replace_lib(object_lib("guideline"));
    glyph.guidelines.push(guideline);

    for contour_index in 0..2 {
        let mut points = Vec::new();
        for point_index in 0..2 {
            let mut point = ContourPoint::new(
                offset + contour_index as f64 * 100.0 + point_index as f64 * 40.0,
                50.0 + point_index as f64 * 80.0,
                PointType::Line,
                point_index == 1,
                Some(Name::new(&format!("point {contour_index} {point_index}")).unwrap()),
                Some(identifier("point", contour_index * 2 + point_index)),
            );
            point.replace_lib(object_lib(&format!("point {contour_index} {point_index}")));
            points.push(point);
        }
        let mut contour = Contour::new(points, Some(identifier("contour", contour_index)));
        contour.replace_lib(object_lib(&format!("contour {contour_index}")));
        glyph.contours.push(contour);
    }
    for component_index in 0..2 {
        let reference = if name == "B" && component_index == 1 {
            "A"
        } else {
            "base"
        };
        let mut component = Component::new(
            Name::new(reference).unwrap(),
            norad::AffineTransform {
                x_scale: 1.0 + component_index as f64 * 0.125,
                xy_scale: 0.125 + component_index as f64 * 0.25,
                yx_scale: -0.25 - component_index as f64 * 0.125,
                y_scale: 0.875 + component_index as f64 * 0.0625,
                x_offset: offset + component_index as f64 * 25.123_456_789,
                y_offset: -12.987_654_321 - component_index as f64,
            },
            Some(identifier("component", component_index)),
        );
        component.replace_lib(object_lib(&format!("component {component_index}")));
        glyph.components.push(component);
    }
    for anchor_index in 0..2 {
        let mut anchor = Anchor::new(
            offset + anchor_index as f64 * 50.123_456_789,
            700.987_654_321 - anchor_index as f64,
            Some(Name::new(&format!("anchor {anchor_index}")).unwrap()),
            Some(norad::Color::new(0.1, 0.2, 0.3, 0.4).unwrap()),
            Some(identifier("anchor", anchor_index)),
        );
        anchor.replace_lib(object_lib(&format!("anchor {anchor_index}")));
        glyph.anchors.push(anchor);
    }
    glyph
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "the fixture intentionally constructs distinct f64 widths with one f32 value"
)]
fn adversarial_fixture() -> (Scratch, Project, BTreeMap<String, Font>) {
    let scratch = Scratch::new();
    let doc = designspace_from_str(DESIGNSPACE).unwrap();
    let exact_width = 600.123_456_789_f64;
    let colliding_width = exact_width + 0.000_000_001;
    assert_ne!(
        exact_width, colliding_width,
        "source widths must be distinct"
    );
    assert_eq!(
        exact_width as f32, colliding_width as f32,
        "source widths must collide after Babelfont narrowing"
    );
    let mut fonts = BTreeMap::new();
    for (filename, offset) in [
        ("Regular.ufo", 0.0),
        ("Heavy.ufo", 100.0),
        ("Wide.ufo", 50.0),
        ("HeavyWide.ufo", 200.0),
    ] {
        let mut font = Font::new();
        font.font_info.family_name = Some("Adversarial Fixture".into());
        font.lib.insert(
            "com.example.unknownFontData".into(),
            plist::Value::Array(vec![0_i64.into(), 1_i64.into(), 255_i64.into()]),
        );
        font.kerning
            .entry(Name::new("A").unwrap())
            .or_default()
            .insert(Name::new("B").unwrap(), -80.5 - offset / 10.0);
        font.images
            .insert(
                "reference.png".into(),
                include_bytes!("fixtures/variable/reference.png").to_vec(),
            )
            .unwrap();
        font.default_layer_mut()
            .insert_glyph(adversarial_glyph("A", exact_width + offset, offset));
        font.default_layer_mut().insert_glyph(adversarial_glyph(
            "B",
            colliding_width + offset,
            offset,
        ));
        font.default_layer_mut().insert_glyph(Glyph::new("base"));
        if filename == "Regular.ufo" {
            font.layers
                .new_layer("intermediate")
                .unwrap()
                .insert_glyph(adversarial_glyph("A", exact_width + 75.0, offset + 75.0));
        }
        fonts.insert(filename.into(), font);
    }
    let project = Project::from_designspace(doc, |filename| {
        Ok(SourceInput::from_font(
            fonts.get(filename).unwrap().clone(),
            scratch.0.join(filename),
        ))
    })
    .unwrap();
    (scratch, project, fonts)
}

fn assert_adversarial_source(actual: &Font, expected: &Font) {
    assert_eq!(actual.font_info, expected.font_info, "font info changed");
    assert_eq!(actual.lib, expected.lib, "font lib changed");
    assert_eq!(actual.kerning, expected.kerning, "kerning changed");
    assert_eq!(actual.images, expected.images, "image data changed");
    for name in ["A", "B", "base"] {
        assert_eq!(
            actual.get_glyph(name),
            expected.get_glyph(name),
            "glyph {name} changed"
        );
    }
}

fn location(weight: f64, width: f64) -> Location {
    [("Weight".into(), weight), ("Width".into(), width)].into()
}

fn assert_single_source_metadata(label: &str, project: Project) {
    let source_ids = project.document_snapshot().source_ids().to_vec();
    assert_eq!(source_ids.len(), 1, "{label} lost its source identity");
    let source = project
        .document_source(source_ids[0])
        .unwrap_or_else(|| panic!("{label} omitted canonical source metadata"));
    assert!(
        source.location().is_empty(),
        "{label} has a nonempty single-source location"
    );
    assert_eq!(
        project.document_sources().count(),
        1,
        "{label} was omitted from the source iterator"
    );
}

#[path = "variable_project/background.rs"]
mod background;
#[path = "variable_project/cleanup.rs"]
mod cleanup;
#[path = "variable_project/clipboard.rs"]
mod clipboard;
#[path = "variable_project/components.rs"]
mod components;
#[path = "variable_project/contour_structure.rs"]
mod contour_structure;
#[path = "variable_project/deletion.rs"]
mod deletion;
#[path = "variable_project/drawing.rs"]
mod drawing;
#[path = "variable_project/effects.rs"]
mod effects;
#[path = "variable_project/geometry.rs"]
mod geometry;
#[path = "variable_project/history.rs"]
mod history;
#[path = "variable_project/imported_contours.rs"]
mod imported_contours;
#[path = "variable_project/interpolation.rs"]
mod interpolation;
#[path = "variable_project/knife.rs"]
mod knife;
#[path = "variable_project/point_edits.rs"]
mod point_edits;
#[path = "variable_project/segments.rs"]
mod segments;
#[path = "variable_project/source_metadata.rs"]
mod source_metadata;
#[path = "variable_project/sources.rs"]
mod sources;
#[path = "variable_project/views.rs"]
mod views;
