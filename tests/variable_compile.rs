// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Live variable compilation must agree with shaping and exported font tables.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use norad::{Contour, ContourPoint, Font, Glyph, Name, PointType};
use runebender::font::DocumentEditError;
use runebender::font::canonical_metadata::KerningParticipant;
use runebender::font::persistence::memory::designspace_from_str;
use runebender::font::project::{DocumentEditOutcome, Project, SourceInput};
use runebender::font::variable::{LayerId, SourceId};
use runebender::text::shape::ShapingFont;
use skrifa::raw::TableProvider as _;

static DATE_FIXTURE_ID: AtomicUsize = AtomicUsize::new(0);

struct SavedSource(PathBuf);

impl SavedSource {
    fn new(date: Option<&str>) -> Self {
        let id = DATE_FIXTURE_ID.fetch_add(1, Ordering::Relaxed);
        let directory = std::env::temp_dir().join(format!(
            "runebender-source-date-{}-{id}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let mut source = project().encode_ufo_source(SourceId(0)).unwrap();
        source.font_info.open_type_head_created = date.map(str::to_owned);
        source.save(directory.join("Source.ufo")).unwrap();
        Self(directory)
    }

    fn path(&self) -> PathBuf {
        self.0.join("Source.ufo")
    }

    fn bytes(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        fn collect(root: &Path, directory: &Path, bytes: &mut BTreeMap<PathBuf, Vec<u8>>) {
            for entry in std::fs::read_dir(directory).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    collect(root, &path, bytes);
                } else {
                    bytes.insert(
                        path.strip_prefix(root).unwrap().to_owned(),
                        std::fs::read(path).unwrap(),
                    );
                }
            }
        }
        let mut bytes = BTreeMap::new();
        collect(&self.0, &self.0, &mut bytes);
        bytes
    }
}

impl Drop for SavedSource {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn edit_width(project: &mut Project, source: SourceId, glyph: &str, width: f64) {
    let layer = project.document_source(source).unwrap().default_layer();
    assert!(
        matches!(
            project.edit_document_layer(glyph, &layer, |draft| {
                draft.set_width(width)?;
                Ok(())
            }),
            Ok(DocumentEditOutcome::Changed { .. })
        ),
        "fixture layer edit must change the document"
    );
}

fn designspace() -> norad::designspace::DesignSpaceDocument {
    designspace_from_str(r#"<designspace format="5.0">
      <axes><axis tag="wght" name="Weight" minimum="400" default="400" maximum="900"/></axes>
      <sources>
        <source filename="Regular.ufo" name="regular"><location><dimension name="Weight" xvalue="400"/></location></source>
        <source filename="Bold.ufo" name="bold"><location><dimension name="Weight" xvalue="900"/></location></source>
      </sources></designspace>"#).unwrap()
}

fn project_from_designspace(doc: norad::designspace::DesignSpaceDocument) -> Project {
    project_with_sources(doc, |_, _| {})
}

fn project_with_sources(
    doc: norad::designspace::DesignSpaceDocument,
    edit: impl Fn(&mut Font, bool),
) -> Project {
    Project::from_designspace(doc, |name| {
        let bold = name == "Bold.ufo";
        let mut font = Font::new();
        font.font_info.family_name = Some("Live Variable".into());
        font.font_info.style_name = Some(if bold { "Bold" } else { "Regular" }.into());
        font.font_info.units_per_em = Some(1000_u32.into());
        font.features = "feature liga { sub A V by AV; } liga;".into();
        for (name, unicode) in [
            (".notdef", None),
            ("A", Some('A')),
            ("V", Some('V')),
            ("AV", None),
        ] {
            let mut glyph = Glyph::new(name);
            glyph.width = if bold { 800.0 } else { 500.0 };
            if let Some(unicode) = unicode {
                glyph.codepoints.insert(unicode);
            }
            let right = if bold { 650.0 } else { 350.0 };
            glyph.contours.push(Contour::new(
                vec![
                    ContourPoint::new(50.0, 0.0, PointType::Line, false, None, None),
                    ContourPoint::new(right, 0.0, PointType::Line, false, None, None),
                    ContourPoint::new(right, 700.0, PointType::Line, false, None, None),
                    ContourPoint::new(50.0, 700.0, PointType::Line, false, None, None),
                ],
                None,
            ));
            font.default_layer_mut().insert_glyph(glyph);
        }
        font.kerning
            .entry(Name::new("A").unwrap())
            .or_default()
            .insert(Name::new("V").unwrap(), if bold { -150.0 } else { -50.0 });
        edit(&mut font, bold);
        Ok(SourceInput::from_font(font, name.into()))
    })
    .unwrap()
}

fn export_component_layouts(
    regular: &[&str],
    bold_layout: &[&str],
) -> Result<runebender::font::compiler::CompiledFont, runebender::font::compiler::CompileError> {
    use runebender::font::compiler::{CompiledFont, ExportCompileOptions};

    let project = project_with_sources(designspace(), |font, bold| {
        let glyph = font.default_layer_mut().get_glyph_mut("AV").unwrap();
        glyph.contours.clear();
        for &reference in if bold { bold_layout } else { regular } {
            glyph.components.push(norad::Component::new(
                Name::new(reference).unwrap(),
                norad::AffineTransform {
                    x_offset: if reference == "V" { 1000.0 } else { 0.0 },
                    ..Default::default()
                },
                None,
            ));
        }
    });
    CompiledFont::export(
        project.babelfont_snapshot().unwrap(),
        ExportCompileOptions {
            production_names: false,
            produce_varc_table: true,
        },
    )
}

#[test]
fn varc_membership_uses_the_default_layout_between_authored_locations() {
    use kurbo::Shape as _;

    let compiled = export_component_layouts(&["A"], &["V"]).unwrap();
    let raw = skrifa::FontRef::new(&compiled.bytes).unwrap();
    let table = raw.varc().unwrap();
    let parts: Vec<_> = table
        .glyph(0)
        .unwrap()
        .components()
        .map(Result::unwrap)
        .map(|c| c.condition_index().unwrap())
        .collect();
    assert_eq!(parts.len(), 2);
    assert_ne!(parts[0], parts[1]);
    let conditions = table.condition_list().unwrap().unwrap();
    assert_eq!(conditions.conditions().len(), 2);
    for (at, left, right) in [
        (0.0, 50.0, 350.0),
        (0.5, 50.0, 500.0),
        (1.0, 1050.0, 1650.0),
    ] {
        let outline = compiled.outline("AV", &[at]).unwrap().unwrap();
        let bounds = outline.bounding_box();
        assert_eq!((bounds.x0, bounds.x1), (left, right));
    }
}

#[test]
fn varc_rejects_ambiguous_matches_in_changing_component_layouts() {
    for (regular, bold, error) in [
        (
            &["A", "A"][..],
            &["A"][..],
            "ambiguous repeated VARC component",
        ),
        (
            &["A", "V"][..],
            &["V", "A"][..],
            "conflicting VARC component order",
        ),
    ] {
        let actual = export_component_layouts(regular, bold).unwrap_err();
        assert!(actual.to_string().contains(error), "{actual}");
    }
}

#[cfg(feature = "woff2")]
#[test]
fn woff2_round_trips_the_compiled_font() {
    let original = project().compile().unwrap();
    let woff2 = original.woff2_bytes().unwrap();
    assert!(woff2.starts_with(b"wOF2"));
    let decoded = wuff::decompress_woff2(&woff2).unwrap();
    let font = runebender::font::compiler::CompiledFont::from_bytes(decoded).unwrap();
    assert_eq!(font.glyph_order, original.glyph_order);
    assert_eq!(
        font.outline("A", &[]).unwrap(),
        original.outline("A", &[]).unwrap()
    );
}

fn project() -> Project {
    project_from_designspace(designspace())
}

#[test]
fn compiled_snapshot_keeps_explicit_creation_time_and_stable_bytes() {
    let mut snapshot = project().babelfont_snapshot().unwrap();
    snapshot.date = "2000-01-01T00:00:00Z".parse().unwrap();
    let first = runebender::font::compiler::CompiledFont::build(snapshot.clone()).unwrap();
    let second = runebender::font::compiler::CompiledFont::build(snapshot).unwrap();
    let font = skrifa::FontRef::new(&first.bytes).unwrap();
    let head = font.head().unwrap();

    assert_eq!(head.created().as_secs(), 3_029_529_600);
    assert_eq!(head.modified(), head.created());
    assert_eq!(first.bytes, second.bytes);
    let head_tag = write_fonts::types::Tag::new(b"head");
    let record = font
        .table_directory()
        .table_records()
        .iter()
        .find(|record| record.tag() == head_tag)
        .unwrap();
    let mut head_bytes = font.table_data(head_tag).unwrap().as_bytes().to_vec();
    head_bytes[8..12].fill(0);
    assert_eq!(
        record.checksum(),
        skrifa::raw::tables::compute_checksum(&head_bytes),
        "normalizing the timestamp must repair the head table checksum"
    );
    assert_eq!(
        skrifa::raw::tables::compute_checksum(&first.bytes),
        0xB1B0_AFBA,
        "normalizing the timestamp must repair the whole-font checksum"
    );
}

#[test]
fn undated_project_reuses_fixed_date_across_compiler_snapshots() {
    let project = project();
    let first = project.babelfont_snapshot().unwrap();
    assert!(
        first.source.is_none(),
        "captured snapshots are filesystem independent"
    );
    let second = project.babelfont_snapshot().unwrap();
    assert_eq!(first.date, second.date);

    let first = runebender::font::compiler::CompiledFont::build(first).unwrap();
    let second = runebender::font::compiler::CompiledFont::build(second).unwrap();
    assert_eq!(first.bytes, second.bytes);
    let head = skrifa::FontRef::new(&first.bytes).unwrap().head().unwrap();
    assert_eq!(head.modified(), head.created());
}

#[test]
fn independent_reopens_preserve_explicit_source_date_and_compile_bytes() {
    let raw = "1998/04/03 02:01:00";
    let source = SavedSource::new(Some(raw));
    let original_bytes = source.bytes();
    let mut compiled_bytes = Vec::new();

    for _ in 0..2 {
        let project = Project::load(&source.path()).unwrap();
        assert_eq!(
            project
                .document_font_info(SourceId(0))
                .unwrap()
                .open_type_head_created
                .as_deref(),
            Some(raw)
        );
        assert_eq!(
            project
                .encode_ufo_source(SourceId(0))
                .unwrap()
                .font_info
                .open_type_head_created
                .as_deref(),
            Some(raw)
        );
        assert_eq!(
            project.babelfont_snapshot().unwrap().date.to_rfc3339(),
            "1998-04-03T02:01:00+00:00"
        );
        let compiled = project.compile().unwrap();
        let font = skrifa::FontRef::new(&compiled.bytes).unwrap();
        let head = font.head().unwrap();
        assert_eq!(head.created().as_secs(), 2_974_413_660);
        assert_eq!(head.modified(), head.created());
        compiled_bytes.push(compiled.bytes);
        assert_eq!(source.bytes(), original_bytes);
    }
    assert_eq!(compiled_bytes[0], compiled_bytes[1]);
}

#[test]
fn independent_reopens_of_undated_source_use_fixed_creation_date() {
    let source = SavedSource::new(None);
    let original_bytes = source.bytes();
    let mut compiled_bytes = Vec::new();

    for _ in 0..2 {
        let project = Project::load(&source.path()).unwrap();
        assert_eq!(
            project
                .document_font_info(SourceId(0))
                .unwrap()
                .open_type_head_created,
            None
        );
        assert_eq!(
            project
                .encode_ufo_source(SourceId(0))
                .unwrap()
                .font_info
                .open_type_head_created,
            None
        );
        assert_eq!(
            project.babelfont_snapshot().unwrap().date.to_rfc3339(),
            "2000-01-01T00:00:00+00:00"
        );
        compiled_bytes.push(project.compile().unwrap().bytes);
        assert_eq!(source.bytes(), original_bytes);
    }
    assert_eq!(compiled_bytes[0], compiled_bytes[1]);
}

#[test]
fn variable_snapshot_uses_default_source_date_without_rewriting_other_sources() {
    let mut project = project();
    for (source, raw) in [
        (SourceId(0), "1998/04/03 02:01:00"),
        (SourceId(1), "2004/05/06 07:08:09"),
    ] {
        project
            .edit_document_source_metadata(source, |draft| {
                let mut info = draft.font_info().clone();
                info.open_type_head_created = Some(raw.into());
                draft.set_font_info(info);
                Ok(())
            })
            .unwrap();
        assert_eq!(
            project
                .encode_ufo_source(source)
                .unwrap()
                .font_info
                .open_type_head_created
                .as_deref(),
            Some(raw)
        );
    }
    assert_eq!(
        project.babelfont_snapshot().unwrap().date.to_rfc3339(),
        "1998-04-03T02:01:00+00:00"
    );
    assert_eq!(
        project
            .document_font_info(SourceId(1))
            .unwrap()
            .open_type_head_created
            .as_deref(),
        Some("2004/05/06 07:08:09")
    );
}

#[test]
fn malformed_explicit_source_date_fails_before_compilation() {
    for raw in [
        "1998-04-03T02:01:00",
        "1998/02/30 02:01:00",
        "1998/04/03 02:01:60",
    ] {
        let mut project = project();
        project
            .edit_document_source_metadata(SourceId(0), |draft| {
                let mut info = draft.font_info().clone();
                info.open_type_head_created = Some(raw.into());
                draft.set_font_info(info);
                Ok(())
            })
            .unwrap();
        assert!(
            project
                .babelfont_snapshot()
                .unwrap_err()
                .to_string()
                .contains("invalid UFO openTypeHeadCreated")
        );
    }
}

#[test]
fn unsaved_variable_document_compiles_outlines_advances_kerning_and_ligatures() {
    let mut project = project();
    let compiled = project.compile().unwrap();
    let font = skrifa::FontRef::new(&compiled.bytes).unwrap();
    assert!(font.fvar().is_ok());
    assert!(font.gvar().is_ok());
    assert!(font.hvar().is_ok());
    for (location, expected) in [(0.0, 450.0), (0.5, 550.0), (1.0, 650.0)] {
        use kurbo::Shape as _;
        let outlines = compiled.outlines(&[location]).unwrap();
        let outline = &outlines.iter().find(|(name, _)| name == "A").unwrap().1;
        assert_eq!(outline.bounding_box().x1, 350.0 + location * 300.0);
        let shaping = ShapingFont::from_bytes((*compiled.bytes).clone())
            .unwrap()
            .at_normalized(vec![location]);
        let shaped = shaping
            .shape_with_features("AV", false, &[("liga".into(), false)])
            .unwrap();
        assert_eq!(shaped.len(), 2);
        assert_eq!(
            shaped[0].x_advance, expected,
            "variable GPOS must contribute kerning at {location}"
        );
        let ligature = shaping.shape("AV", false).unwrap();
        assert_eq!(ligature.len(), 1);
        assert_eq!(shaping.glyph_name(ligature[0].glyph_id), Some("AV"));
    }
    edit_width(&mut project, SourceId(1), "A", 1000.0);
    let edited = project.compile().unwrap();
    let shaped = ShapingFont::from_bytes((*edited.bytes).clone())
        .unwrap()
        .at_normalized(vec![1.0])
        .shape("A", false)
        .unwrap();
    assert_eq!(
        shaped[0].x_advance, 1000.0,
        "compile must see unsaved source edits"
    );
    assert_ne!(edited.bytes, compiled.bytes);
}

#[test]
fn compiler_quantizes_exact_editable_metrics_only_in_its_snapshot() {
    let mut project = project();
    edit_width(&mut project, SourceId(0), "A", 500.6);
    let mut metadata = project.document_font_metadata(SourceId(0)).unwrap().clone();
    metadata
        .set_kerning_pair(
            KerningParticipant::glyph("A").unwrap(),
            KerningParticipant::glyph("V").unwrap(),
            Some(-50.5),
        )
        .unwrap();
    assert!(matches!(
        project.edit_document_source_metadata(SourceId(0), |draft| {
            draft.set_font_metadata(metadata);
            Ok(())
        }),
        Ok(DocumentEditOutcome::Changed { .. })
    ));
    let exact = project.encode_ufo_source(SourceId(0)).unwrap();
    assert_eq!(
        exact.get_glyph("A").unwrap().width,
        500.6,
        "editable advance must remain exact"
    );
    assert_eq!(
        exact.kerning[&Name::new("A").unwrap()][&Name::new("V").unwrap()],
        -50.5,
        "editable kerning must remain exact"
    );

    let compiled = project.compile().unwrap();
    let shaped = ShapingFont::from_bytes((*compiled.bytes).clone())
        .unwrap()
        .at_normalized(vec![0.0])
        .shape_with_features("AV", false, &[("liga".into(), false)])
        .unwrap();
    assert_eq!(
        shaped[0].x_advance, 450.0,
        "compiled advance and kerning must use rounded OpenType values"
    );
    let still_exact = project.encode_ufo_source(SourceId(0)).unwrap();
    assert_eq!(
        still_exact.get_glyph("A").unwrap().width,
        500.6,
        "compilation must not rewrite the editable advance"
    );
    assert_eq!(
        still_exact.kerning[&Name::new("A").unwrap()][&Name::new("V").unwrap()],
        -50.5,
        "compilation must not rewrite editable kerning"
    );
}

#[test]
fn canonical_layer_transaction_invalidates_compiled_preview() {
    let mut project = project();
    let initial = project.compiled_preview().unwrap();
    let revision = project.document_revision();
    let layer = LayerId {
        source: SourceId(0),
        name: "public.default".into(),
    };
    let outcome = project
        .edit_document_layer("A", &layer, |draft| {
            assert!(draft.set_width(720.4)?, "advance did not change");
            Ok(())
        })
        .unwrap();
    let DocumentEditOutcome::Changed {
        revision: changed_revision,
        change,
    } = outcome
    else {
        panic!("canonical edit reported no change");
    };
    assert_eq!(
        changed_revision,
        revision + 1,
        "canonical edit reported the wrong revision"
    );
    assert!(
        change.requires_compilation(),
        "advance edit did not invalidate compilation"
    );
    assert_eq!(
        project.document_layer("A", &layer).unwrap().width(),
        720.4,
        "canonical advance lost precision"
    );

    let edited = project.compiled_preview().unwrap();
    assert!(
        !std::sync::Arc::ptr_eq(&initial, &edited),
        "canonical edit reused a stale compiled preview"
    );
    let shaped = ShapingFont::from_bytes((*edited.bytes).clone())
        .unwrap()
        .at_normalized(vec![0.0])
        .shape("A", false)
        .unwrap();
    assert_eq!(
        shaped[0].x_advance, 720.0,
        "compiled preview missed the canonical advance edit"
    );
}

#[test]
fn text_buffer_applies_variable_kerning_once_and_reuses_compilation_across_locations() {
    use runebender::text::buffer::{TextBuffer, TextGlyphInventory, TextKerningModel};
    let mut project = project();
    let compiled = project.compiled_preview().unwrap();
    assert!(std::sync::Arc::ptr_eq(
        &compiled,
        &project.compiled_preview().unwrap()
    ));
    project.set_preview_location([("Weight".into(), 1.0)].into());
    assert!(
        std::sync::Arc::ptr_eq(&compiled, &project.compiled_preview().unwrap()),
        "slider-only location changes must reuse immutable compiled inputs"
    );
    let mut buffer = TextBuffer::new();
    buffer.set_glyph_inventory(TextGlyphInventory::from_project(&project, SourceId(0)).unwrap());
    buffer.set_kerning_model(TextKerningModel::from_project(&project, SourceId(0)).unwrap());
    buffer.set_feature_overrides(vec![("liga".into(), false)]);
    buffer.set_compiled_font(Some(compiled.bytes.clone()), vec![1.0]);
    buffer.insert_character('A');
    buffer.insert_character('V');
    let layout = buffer.layout(1000.0);
    assert_eq!(
        layout.items[1].x, 650.0,
        "GPOS must not receive an additional UFO kerning adjustment"
    );
    buffer.set_compiled_font(Some(compiled.bytes.clone()), vec![0.0]);
    buffer.refresh_shaping();
    assert_eq!(buffer.layout(1000.0).items[1].x, 450.0);
}

#[test]
fn designspace_rules_are_present_in_the_compiled_variable_shaper() {
    let weight_rule = |minimum| norad::designspace::Rule {
        name: Some("weight alternate".into()),
        condition_sets: vec![norad::designspace::ConditionSet {
            conditions: vec![norad::designspace::Condition {
                name: "Weight".into(),
                minimum: Some(minimum),
                maximum: None,
            }],
        }],
        substitutions: vec![norad::designspace::Substitution {
            name: Name::new("A").unwrap(),
            with: Name::new("V").unwrap(),
        }],
    };
    let overlap_rule = || {
        let mut rule = weight_rule(800.0);
        rule.substitutions[0].name = Name::new("V").unwrap();
        rule.substitutions[0].with = Name::new("AV").unwrap();
        rule
    };

    let mut doc = designspace();
    doc.rules.rules.push(weight_rule(650.0));
    let project = project_from_designspace(doc);
    let compiled = project.compile().unwrap();
    for (location, name) in [(0.0, "A"), (1.0, "V")] {
        let shaping = ShapingFont::from_bytes((*compiled.bytes).clone())
            .unwrap()
            .at_normalized(vec![location]);
        let shaped = shaping.shape("A", false).unwrap();
        assert_eq!(shaping.glyph_name(shaped[0].glyph_id), Some(name));
    }

    let mut doc = designspace();
    doc.rules.rules.push(weight_rule(650.0));
    doc.rules.rules.push(overlap_rule());
    let project = project_from_designspace(doc);
    let compiled = project.compile().unwrap();
    for (location, name) in [(0.0, "A"), (0.6, "V"), (0.9, "AV")] {
        let shaping = ShapingFont::from_bytes((*compiled.bytes).clone())
            .unwrap()
            .at_normalized(vec![location]);
        let shaped = shaping.shape("A", false).unwrap();
        assert_eq!(shaping.glyph_name(shaped[0].glyph_id), Some(name));
    }

    let mut doc = designspace();
    doc.rules.rules.push(weight_rule(650.25));
    doc.rules.rules.push(overlap_rule());
    let project = project_from_designspace(doc);
    let compiled = project.compile().unwrap();
    for (location, name) in [(0.5, "A"), (0.501, "V"), (0.9, "AV")] {
        let shaping = ShapingFont::from_bytes((*compiled.bytes).clone())
            .unwrap()
            .at_normalized(vec![location]);
        let shaped = shaping.shape("A", false).unwrap();
        assert_eq!(shaping.glyph_name(shaped[0].glyph_id), Some(name));
    }
}

#[test]
fn rules_address_keyword_and_digit_prefixed_names() {
    let mut doc = designspace();
    doc.rules.rules.push(norad::designspace::Rule {
        name: None,
        condition_sets: vec![norad::designspace::ConditionSet {
            conditions: vec![norad::designspace::Condition {
                name: "Weight".into(),
                minimum: Some(700.0),
                maximum: None,
            }],
        }],
        substitutions: vec![norad::designspace::Substitution {
            name: Name::new("table").unwrap(),
            with: Name::new("3alt").unwrap(),
        }],
    });
    let project = project_with_sources(doc, |font, _| {
        let mut base = Glyph::new("table");
        base.codepoints.insert('T');
        base.width = 500.0;
        font.default_layer_mut().insert_glyph(base);
        let mut alternate = Glyph::new("3alt");
        alternate.width = 700.0;
        font.default_layer_mut().insert_glyph(alternate);
    });
    let compiled = project.compile().unwrap();
    let font = ShapingFont::from_bytes((*compiled.bytes).clone()).unwrap();
    for (at, expected) in [(0.0, "table"), (1.0, "3alt")] {
        let located = font.clone().at_normalized(vec![at]);
        let shaped = located.shape("T", false).unwrap();
        assert_eq!(located.glyph_name(shaped[0].glyph_id), Some(expected));
    }
}

#[test]
fn compiled_and_live_gdef_classes_preserve_unassigned_and_component() {
    use runebender::text::layout_tables::{LayoutInputs, build_shaping_font};
    let project = project_with_sources(designspace(), |font, _| {
        let mut classes = plist::Dictionary::new();
        classes.insert("A".into(), "unassigned".into());
        classes.insert("V".into(), "component".into());
        font.lib
            .insert("public.openTypeCategories".into(), classes.into());
    });
    let live =
        build_shaping_font(&LayoutInputs::from_project(&project, SourceId(0)).unwrap()).unwrap();
    let compiled = project.compile().unwrap();
    let exported = ShapingFont::from_bytes((*compiled.bytes).clone()).unwrap();
    for font in [live, exported] {
        assert_eq!(font.glyph_class("A"), Some(0));
        assert_eq!(font.glyph_class("V"), Some(4));
    }
}

#[test]
fn live_shaping_uses_nested_feature_includes() {
    use runebender::text::layout_tables::{LayoutInputs, build_shaping_font};
    let fixture = SavedSource::new(None);
    let path = fixture.path();
    std::fs::write(path.join("features.fea"), "include(layout.fea);").unwrap();
    std::fs::write(path.join("layout.fea"), "include(ligatures.fea);").unwrap();
    std::fs::write(
        path.join("ligatures.fea"),
        "feature liga { sub A V by AV; } liga;",
    )
    .unwrap();
    let project = Project::load(&path).unwrap();
    let inputs = LayoutInputs::from_project(&project, SourceId(0)).unwrap();
    let font = build_shaping_font(&inputs).unwrap();
    let shaped = font.shape("AV", false).unwrap();
    assert_eq!(shaped.len(), 1);
    assert_eq!(font.glyph_name(shaped[0].glyph_id), Some("AV"));
}

#[test]
fn empty_nondefault_kerning_matches_static_export_at_and_between_masters() {
    use runebender::text::layout_tables::{LayoutInputs, build_shaping_font};
    let project = project_with_sources(designspace(), |font, bold| {
        font.features.clear();
        if bold {
            font.kerning.clear();
        }
    });
    for (at, expected) in [(0.5, 600.0), (1.0, 750.0)] {
        let location = [("Weight".to_owned(), at)].into();
        let inputs = if at == 1.0 {
            LayoutInputs::from_project(&project, SourceId(1)).unwrap()
        } else {
            LayoutInputs::at_location(&project, &location, SourceId(1))
                .unwrap()
                .0
        };
        let live = build_shaping_font(&inputs).unwrap();
        let compiled = project.compile_static(&location).unwrap();
        let exported = ShapingFont::from_bytes((*compiled.bytes).clone()).unwrap();
        for font in [live, exported] {
            assert_eq!(font.shape("AV", false).unwrap()[0].x_advance, expected);
        }
    }
}

#[test]
fn sparse_composites_inherit_the_transformed_anchor_at_their_layer() {
    use runebender::text::layout_tables::LayoutInputs;
    let mut doc = designspace();
    let mut sparse = doc.sources[0].clone();
    sparse.layer = Some("brace".into());
    sparse.name = Some("intermediate".into());
    sparse.location[0].xvalue = Some(650.0);
    doc.sources.push(sparse);
    let project = project_with_sources(doc, |font, bold| {
        let component = norad::Component::new(
            Name::new("A").unwrap(),
            norad::AffineTransform {
                x_offset: 12.0,
                ..Default::default()
            },
            None,
        );
        let anchor = |x| norad::Anchor::new(x, 700.0, Some(Name::new("top").unwrap()), None, None);
        font.default_layer_mut()
            .get_glyph_mut("A")
            .unwrap()
            .anchors
            .push(anchor(100.0));
        let glyph = font.default_layer_mut().get_glyph_mut("AV").unwrap();
        glyph.contours.clear();
        glyph.components.push(component.clone());
        if !bold {
            let mut base = font.get_glyph("A").unwrap().clone();
            base.anchors = vec![anchor(200.0)];
            let composite = font.get_glyph("AV").unwrap().clone();
            let layer = font.layers.new_layer("brace").unwrap();
            layer.insert_glyph(base);
            layer.insert_glyph(composite);
        }
    });
    let snapshot = project.babelfont_snapshot().unwrap();
    let glyph = snapshot.glyphs.iter().find(|g| g.name == "AV").unwrap();
    let layer = glyph
        .layers
        .iter()
        .find(|layer| layer.location.is_some())
        .unwrap();
    assert_eq!(layer.anchors[0].x, 212.0);
    let (inputs, _) =
        LayoutInputs::at_location(&project, &[("Weight".into(), 0.5)].into(), SourceId(0)).unwrap();
    let glyph = inputs
        .glyphs
        .iter()
        .find(|glyph| glyph.name == "AV")
        .unwrap();
    assert_eq!(glyph.anchors, [("top".into(), 212.0, 700.0)]);
}

#[test]
fn canonical_source_metadata_transaction_is_atomic_and_invalidates_compile() {
    let mut project = project();
    let source = SourceId(0);
    let original = project.document_feature_text(source).unwrap().to_owned();
    let revision = project.document_revision();
    let initial = project.compiled_preview().unwrap();

    let unchanged = project
        .edit_document_source_metadata(source, |draft| {
            assert!(
                !draft.set_feature_text(original.clone()),
                "equal feature text changed"
            );
            Ok(())
        })
        .unwrap();
    assert_eq!(
        unchanged,
        DocumentEditOutcome::Unchanged { revision },
        "no-op metadata draft committed"
    );

    let rejected = project
        .edit_document_source_metadata(source, |draft| {
            assert!(
                draft.set_feature_text("feature liga { sub A by V; } liga;".into()),
                "rejected draft did not change"
            );
            Err(DocumentEditError::Rejected)
        })
        .unwrap_err();
    assert_eq!(
        rejected,
        DocumentEditError::Rejected,
        "metadata draft returned the wrong error"
    );
    assert_eq!(
        project.document_feature_text(source),
        Some(original.as_str()),
        "rejected metadata draft leaked its value"
    );
    assert_eq!(
        project.document_revision(),
        revision,
        "rejected metadata draft advanced the revision"
    );

    let feature_text =
        "conditionset Heavy { wght 650.25 900; } Heavy; variation rvrn Heavy { sub A by V; } rvrn;";
    let changed = project
        .edit_document_source_metadata(source, |draft| {
            assert!(
                draft.set_feature_text(feature_text.into()),
                "feature text did not change"
            );
            Ok(())
        })
        .unwrap();
    let DocumentEditOutcome::Changed {
        revision: changed_revision,
        change,
    } = changed
    else {
        panic!("metadata edit reported no change");
    };
    assert_eq!(
        changed_revision,
        revision + 1,
        "metadata edit reported the wrong revision"
    );
    assert!(
        change.affected_layers().is_empty() && change.dependent_layers().is_empty(),
        "source metadata edit reported layer changes"
    );
    assert_eq!(
        change.source_metadata(),
        &[source],
        "source metadata invalidation is wrong"
    );
    assert!(
        change.metadata_changed(),
        "metadata change was not reported"
    );
    assert!(
        !change.geometry_changed() && !change.metrics_changed(),
        "metadata edit reported geometry or metrics"
    );
    assert!(
        change.requires_compilation(),
        "feature edit did not invalidate compilation"
    );
    assert_eq!(
        project.document_feature_text(source),
        Some(feature_text),
        "canonical feature text was not committed"
    );
    assert_eq!(
        project.encode_ufo_source(source).unwrap().features,
        feature_text,
        "format projection missed canonical feature text"
    );
    let edited = project.compiled_preview().unwrap();
    assert!(
        !std::sync::Arc::ptr_eq(&initial, &edited),
        "metadata edit reused a stale compiled preview"
    );
}

#[test]
fn source_structure_history_invalidates_compiled_preview() {
    let mut project = project();
    let initial = project.compiled_preview().unwrap();
    let original_order: Vec<_> = project
        .compiler_structure()
        .unwrap()
        .sources
        .iter()
        .map(|source| source.id())
        .collect();
    assert_eq!(original_order, vec![SourceId(0), SourceId(1)]);

    let location = std::collections::HashMap::from([("Weight".into(), 0.5)]);
    let added = project
        .add_interpolated_source("Medium", "M09Medium.ufo", &location)
        .unwrap();
    let after_add = project.compiled_preview().unwrap();
    assert!(!std::sync::Arc::ptr_eq(&initial, &after_add));
    assert_eq!(
        project
            .compiler_structure()
            .unwrap()
            .sources
            .iter()
            .map(|source| source.id())
            .collect::<Vec<_>>(),
        vec![SourceId(0), SourceId(1), added]
    );

    assert!(project.move_source(added, 0).unwrap());
    let after_move = project.compiled_preview().unwrap();
    assert!(!std::sync::Arc::ptr_eq(&after_add, &after_move));
    assert_eq!(
        project
            .compiler_structure()
            .unwrap()
            .sources
            .iter()
            .map(|source| source.id())
            .collect::<Vec<_>>(),
        vec![added, SourceId(0), SourceId(1)]
    );

    assert!(
        project
            .undo_sources(runebender::font::history::HistoryDirection::Undo)
            .unwrap()
    );
    let after_move_undo = project.compiled_preview().unwrap();
    assert!(!std::sync::Arc::ptr_eq(&after_move, &after_move_undo));
    assert_eq!(
        project
            .compiler_structure()
            .unwrap()
            .sources
            .iter()
            .map(|source| source.id())
            .collect::<Vec<_>>(),
        vec![SourceId(0), SourceId(1), added]
    );

    assert!(
        project
            .undo_sources(runebender::font::history::HistoryDirection::Undo)
            .unwrap()
    );
    let after_add_undo = project.compiled_preview().unwrap();
    assert!(!std::sync::Arc::ptr_eq(&after_move_undo, &after_add_undo));
    assert_eq!(
        project
            .compiler_structure()
            .unwrap()
            .sources
            .iter()
            .map(|source| source.id())
            .collect::<Vec<_>>(),
        original_order
    );
    assert_eq!(after_add_undo.bytes, initial.bytes);

    assert!(
        project
            .undo_sources(runebender::font::history::HistoryDirection::Redo)
            .unwrap()
    );
    let after_add_redo = project.compiled_preview().unwrap();
    assert!(!std::sync::Arc::ptr_eq(&after_add_undo, &after_add_redo));
    assert!(
        project
            .undo_sources(runebender::font::history::HistoryDirection::Redo)
            .unwrap()
    );
    let after_move_redo = project.compiled_preview().unwrap();
    assert!(!std::sync::Arc::ptr_eq(&after_add_redo, &after_move_redo));
    assert_eq!(
        project
            .compiler_structure()
            .unwrap()
            .sources
            .iter()
            .map(|source| source.id())
            .collect::<Vec<_>>(),
        vec![added, SourceId(0), SourceId(1)]
    );
}

#[test]
fn shared_feature_edits_and_variable_drafts_do_not_depend_on_selected_master() {
    let mut project = project();
    let default_source = SourceId(0);
    let other_source = SourceId(1);
    let other_features = project
        .document_feature_text(other_source)
        .unwrap()
        .to_owned();
    project.select_source(1);
    let draft =
        "conditionset Heavy { wght 650.25 900; } Heavy; variation rvrn Heavy { sub A by V; } rvrn;";
    project.check_features(draft).unwrap();
    assert_eq!(
        project.document_feature_text(default_source),
        Some(other_features.as_str()),
        "checking must not apply a draft"
    );
    assert!(project.set_feature_text(draft.into()));
    assert_eq!(project.document_feature_text(default_source), Some(draft));
    assert_eq!(
        project.document_feature_text(other_source),
        Some(other_features.as_str()),
        "other UFO feature files are preserved"
    );
    let compiled = project.compile().unwrap();
    let shaper = ShapingFont::from_bytes((*compiled.bytes).clone())
        .unwrap()
        .at_normalized(vec![1.0]);
    let shaped = shaper.shape("A", false).unwrap();
    assert_eq!(shaper.glyph_name(shaped[0].glyph_id), Some("V"));
}

#[test]
fn mark_positioning_tracks_live_anchors_in_both_masters() {
    let mut project = project();
    project
        .add_document_glyph("acutecomb", 0.0, Some(0x301))
        .unwrap();
    let layers = project
        .document_sources()
        .map(|source| source.default_layer())
        .collect::<Vec<_>>();
    for (index, layer) in layers.into_iter().enumerate() {
        assert!(matches!(
            project.edit_document_layer("A", &layer, |draft| {
                draft.add_anchor(
                    "top".into(),
                    kurbo::Point::new(250.0 + index as f64 * 150.0, 700.0 + index as f64 * 200.0),
                )?;
                Ok(())
            }),
            Ok(DocumentEditOutcome::Changed { .. })
        ));
        assert!(matches!(
            project.edit_document_layer("acutecomb", &layer, |draft| {
                draft.add_anchor("_top".into(), kurbo::Point::new(100.0, 0.0))?;
                Ok(())
            }),
            Ok(DocumentEditOutcome::Changed { .. })
        ));
    }
    // With no declared language systems, fontc puts generated marks under DFLT. Its
    // generated Latin kerning creates a latn GPOS record, so a Latin run selects that
    // record and does not inherit DFLT's mark feature.
    let implicit = project.compile().unwrap();
    let shaper = ShapingFont::from_bytes((*implicit.bytes).clone()).unwrap();
    let text = "A\u{301}";
    assert_eq!(shaper.shape(text, false).unwrap()[1].y_offset, 0.0);
    let default_script = shaper
        .shape_with_options(text, false, &[], Some("Zzzz"), None)
        .unwrap();
    assert_eq!(default_script[1].y_offset, 700.0);

    let features = project.document_feature_text(SourceId(0)).unwrap();
    assert!(project.set_feature_text(format!(
        "languagesystem DFLT dflt; languagesystem latn dflt;\n{features}"
    )));
    let compiled = project.compile().unwrap();
    for (location, y) in [(0.0, 700.0), (0.5, 800.0), (1.0, 900.0)] {
        let shaping = ShapingFont::from_bytes((*compiled.bytes).clone())
            .unwrap()
            .at_normalized(vec![location]);
        let shaped = shaping.shape("A\u{301}", false).unwrap();
        assert_eq!(shaped.len(), 2);
        assert_eq!(shaped[1].y_offset, y);
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn background_preview_coalesces_edits_and_never_publishes_a_stale_revision() {
    let mut project = project();
    assert!(project.request_preview().unwrap().is_none());
    for width in [850.0, 900.0, 1050.0] {
        edit_width(&mut project, SourceId(1), "A", width);
        assert!(project.request_preview().unwrap().is_none());
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let compiled = loop {
        if let Some(compiled) = project.request_preview().unwrap() {
            break compiled;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "preview worker must complete"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    let shaped = ShapingFont::from_bytes((*compiled.bytes).clone())
        .unwrap()
        .at_normalized(vec![1.0])
        .shape("A", false)
        .unwrap();
    assert_eq!(shaped[0].x_advance, 1050.0);
    assert!(project.preview_job().is_none());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_held_preview_starts_no_compile_until_the_gesture_ends() {
    use std::sync::atomic::Ordering;
    let mut project = project();
    let hold = project.preview_hold();
    hold.store(true, Ordering::Relaxed);
    edit_width(&mut project, SourceId(1), "A", 900.0);
    // Well past the debounce: only the hold keeps the snapshot from being taken.
    let held_until = std::time::Instant::now() + std::time::Duration::from_millis(600);
    while std::time::Instant::now() < held_until {
        assert!(project.request_preview().unwrap().is_none());
        assert!(
            project.preview_job().is_none(),
            "no compile during a gesture"
        );
        assert!(project.preview_pending(), "the preview is still wanted");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    hold.store(false, Ordering::Relaxed);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let compiled = loop {
        if let Some(compiled) = project.request_preview().unwrap() {
            break compiled;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "preview worker must complete"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    let shaped = ShapingFont::from_bytes((*compiled.bytes).clone())
        .unwrap()
        .at_normalized(vec![1.0])
        .shape("A", false)
        .unwrap();
    assert_eq!(shaped[0].x_advance, 900.0);
}

#[test]
fn production_export_uses_ufo_names_while_preview_keeps_source_names() {
    let mut font = project().encode_ufo_source(SourceId(0)).unwrap();
    let mut names = plist::Dictionary::new();
    names.insert("A".into(), "uni0041".into());
    font.lib
        .insert("public.postscriptNames".into(), names.into());
    let project = Project::from_source(SourceInput::from_font(font, "Fixture.ufo".into())).unwrap();
    let compiled = project.compile().unwrap();
    assert!(compiled.glyph_ids.contains_key("A"));
    let exported = runebender::font::compiler::CompiledFont::export(
        project.babelfont_snapshot().unwrap(),
        runebender::font::compiler::ExportCompileOptions::default(),
    )
    .unwrap();
    let post = skrifa::FontRef::new(&exported.bytes)
        .unwrap()
        .post()
        .unwrap();
    assert!(post.glyph_names().any(|(_, name)| name == "uni0041"));
    let preview = project.compiled_preview().unwrap();
    let post = skrifa::FontRef::new(&preview.bytes)
        .unwrap()
        .post()
        .unwrap();
    assert!(post.glyph_names().any(|(_, name)| name == "A"));
}
