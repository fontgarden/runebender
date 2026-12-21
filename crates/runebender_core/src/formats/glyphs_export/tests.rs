// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

#![cfg(test)]

use super::*;

#[test]
fn edited_feature_program_preserves_unchanged_glyphs_records() {
    let mut font = Glyphs3::default();
    let before = "@Letters = [A B];
languagesystem DFLT dflt;
feature liga { sub A B by AB; } liga;";
    merge_feature_records(&mut font, before).unwrap();
    font.classes[0].automatic = true;
    font.feature_prefixes[0].automatic = true;
    font.features[0].automatic = true;

    let after = before.replace("by AB", "by A_B");
    merge_feature_records(&mut font, &after).unwrap();

    assert!(font.classes[0].automatic);
    assert!(font.feature_prefixes[0].automatic);
    assert!(!font.features[0].automatic);
    assert_eq!(font.features[0].code, "sub A B by A_B;");
}

#[test]
fn appended_features_preserve_native_program_and_validate_every_new_block() {
    use glyphslib::common::{Feature, FeaturePrefix};

    let mut font = Glyphs3::default();
    font.feature_prefixes.push(FeaturePrefix {
        name: "Native".into(),
        code: "include(external.fea);".into(),
        ..Default::default()
    });
    font.features.push(Feature {
        tag: "dist".into(),
        code: "pos ka-deva 10;".into(),
        automatic: true,
        notes: Some("Retain this feature".into()),
        ..Default::default()
    });
    font.features.push(Feature {
        disabled: true,
        tag: "dist".into(),
        ..Default::default()
    });
    let original = font.clone();
    let before = super::super::glyphs_import::feature_text(&font);
    let first = format!("{before}\nfeature RBqa {{ pos alef-ar 7; }} RBqa;");
    for invalid in [
        format!("{first}\nfeature dist {{ pos ka-deva 9; }} kern;"),
        format!("{first}\nlanguagesystem DFLT dflt;"),
        format!("{first}\nfeature dist useExtension {{ pos ka-deva 9; }} dist;"),
        first.replace("external.fea", "changed.fea"),
    ] {
        assert!(merge_feature_records(&mut font, &invalid).is_err());
        assert_eq!(font, original);
    }
    let text = format!("{first}\nfeature dist {{ pos ka-deva 9; }} dist;");
    merge_feature_records(&mut font, &text).unwrap();
    let added = font.features.split_off(original.features.len());
    assert_eq!(font, original);
    assert_eq!(added.len(), 2);
    assert_eq!(added[0].tag, "RBqa");
    assert_eq!(added[0].code, "pos alef-ar 7;");
    assert_eq!(added[1].tag, "dist");
    assert_eq!(added[1].code, "pos ka-deva 9;");
    assert!(!added[1].automatic && added[1].notes.is_none());
}

#[test]
fn saving_a_glyphs_working_copy_publishes_edited_inline_features() {
    let scratch = crate::helper_process::TemporaryDirectory::new("glyphs-features").unwrap();
    let path = scratch.path().join("TestSans.glyphs");
    std::fs::write(&path, SOURCE).unwrap();
    let mut project = crate::font::project::Project::load(&path).unwrap();
    assert!(project.set_feature_text("feature salt { sub A by B; } salt;".into()));
    project.save().unwrap();

    let reopened = GlyphsFont::load(&path).unwrap();
    let features = &reopened.as_glyphs3().unwrap().features;
    assert_eq!(features[0].tag, "salt");
    assert_eq!(features[0].code, "sub A by B;");
}

#[test]
fn saving_a_glyphs_package_edits_external_code_in_place() {
    let scratch = crate::helper_process::TemporaryDirectory::new("glyphspackage-features").unwrap();
    let path = scratch.path().join("TestSans.glyphspackage");
    GlyphsFont::load_str(SOURCE).unwrap().save(&path).unwrap();
    let feature_dir = path.join("features");
    std::fs::create_dir(&feature_dir).unwrap();
    std::fs::write(feature_dir.join("salt.fea"), "sub A by B;\n").unwrap();
    let languages = feature_dir.join("_Languagesystems.fea");
    std::fs::write(&languages, "languagesystem DFLT dflt;\n\n").unwrap();
    let mut project = crate::font::project::Project::load(&path).unwrap();
    let before = project
        .document_feature_text(crate::font::variable::SourceId(0))
        .unwrap();
    assert!(project.set_feature_text(before.replace("sub A by B;", "sub B by A;")));
    project.save().unwrap();
    assert_eq!(
        std::fs::read_to_string(feature_dir.join("salt.fea")).unwrap(),
        "sub B by A;\n"
    );
    assert_eq!(
        std::fs::read_to_string(languages).unwrap(),
        "languagesystem DFLT dflt;\n\n"
    );
}

#[test]
fn os2_parameters_keep_inherited_values_and_preserve_unedited_encodings() {
    let source = SOURCE.replace("unitsPerEm = 1000;", r#"unitsPerEm = 1000; customParameters = ({ name = panose; value = (2,6,6,9,3,5,2,8,1,4); }, { name = isFixedPitch; value = 1; }, { name = winDescent; value = -334; }, { name = vendorID; value = TEST; }, {name = fsType; value = 4;}, {name = "Use Typo Metrics"; value = "true";});"#);
    let (mut font, mut sources) = convert_source("glyphs-os2-writeback", &source);
    assert_eq!(
        sources[0].font.font_info.open_type_os2_win_descent,
        Some(334)
    );
    let original = font.clone();
    assert!(!merge(&mut font, &sources, None).unwrap().master_metrics);
    assert_eq!(font, original);
    let info = &mut sources[0].font.font_info;
    assert_eq!(info.postscript_is_fixed_pitch, Some(true));
    assert_eq!(info.open_type_os2_panose.unwrap().proportion, 9);
    info.open_type_os2_panose.as_mut().unwrap().proportion = 3;
    info.postscript_is_fixed_pitch = Some(false);
    info.open_type_os2_vendor_id = Some("EDIT".into());
    info.open_type_os2_type = Some(vec![3, 8]);
    info.open_type_os2_selection = None;
    assert!(merge(&mut font, &sources, None).unwrap().master_metrics);
    assert_eq!(font.custom_parameters, original.custom_parameters);
    let params = &font.masters[0].custom_parameters;
    assert!(params.iter().any(|p| p.name == "panose"
        && super::super::glyphs_import::projected_panose(&p.value).unwrap()[3] == 3));
    assert!(
        params
            .iter()
            .any(|p| p.name == "vendorID" && p.value.as_str() == Some("EDIT"))
    );
    assert!(
        params
            .iter()
            .any(|p| p.name == "isFixedPitch" && p.value.as_i64() == Some(0))
    );
    assert!(
        params.iter().any(|p| p.name == "fsType"
            && super::super::glyphs_import::embedding_bits(&p.value) == [3, 8])
    );
    assert!(
        params
            .iter()
            .any(|p| p.name == "Use Typo Metrics" && p.value.as_i64() == Some(0))
    );
}

#[test]
fn bracket_rule_addition_and_removal_preserve_the_base_glyph() {
    let text = SOURCE.replace(
        "fontMaster = (",
        "axes = ({name = Weight; tag = wght;}); fontMaster = (",
    );
    let (mut font, mut working) = convert_source("glyphs-bracket-structure", &text);
    let base = font.glyphs[0].clone();
    let mut ds = crate::font::persistence::memory::designspace_from_str(r#"<designspace format="4.1">
        <axes><axis name="Weight" tag="wght" minimum="100" default="100" maximum="900"/></axes>
        <rules><rule><conditionset><condition name="Weight" minimum="550"/></conditionset><sub name="A" with="A.BRACKET.1"/></rule></rules>
        <sources><source filename="TestSans-Regular.ufo"><location><dimension name="Weight" xvalue="100"/></location></source></sources></designspace>"#).unwrap();
    let mut alternate = norad::Glyph::new("A.BRACKET.1");
    alternate.width = 630.0;
    working[0].font.default_layer_mut().insert_glyph(alternate);
    let changes = merge(&mut font, &working, Some(&ds)).unwrap();
    assert!(changes.glyphs.contains("A"));
    assert_eq!(font.glyphs.len(), 2);
    assert_eq!(font.glyphs[0].layers[0], base.layers[0]);
    let brackets = bracket_alternates(&font);
    assert_eq!(brackets[0].bounds, [(Some(550.), None)]);
    assert_eq!(brackets[0].layers["m01"].width, 630.);
    ds.rules.rules.clear();
    assert!(merge(&mut font, &working, Some(&ds)).is_err());
    working[0]
        .font
        .default_layer_mut()
        .remove_glyph("A.BRACKET.1");
    merge(&mut font, &working, Some(&ds)).unwrap();
    assert_eq!(font.glyphs[0], base);
}

#[test]
fn appended_axis_and_explicit_map_project_native_master_locations() {
    let (mut font, _) = convert("glyphs-new-axis");
    let ds = crate::font::persistence::memory::designspace_from_str(r#"<designspace format="4.1">
        <axes><axis name="Weight" tag="wght" minimum="100" default="400" maximum="900">
        <map input="100" output="10"/><map input="400" output="50"/><map input="900" output="100"/></axis></axes>
        <sources><source filename="TestSans-Regular.ufo"><location><dimension name="Weight" xvalue="50"/></location></source></sources></designspace>"#).unwrap();
    assert!(merge_axes(&mut font, &ds).unwrap());
    assert_eq!(font.axes[0].tag, "wght");
    assert_eq!(font.masters[0].axes_values, [50.]);
    assert_eq!(
        super::super::glyphs_import::axis_mapping(&font, 0),
        vec![(100., 10.), (400., 50.), (900., 100.)]
    );
    assert!(!merge_axes(&mut font, &ds).unwrap());
}

#[test]
fn guarded_structural_package_save_reopens_compiles_and_runs_fontspector() {
    use crate::analysis::{
        fontspector,
        google_fonts::{QaProfile, Severity},
    };
    use norad::designspace::{DesignSpaceDocument, Dimension, Instance, Source};
    let scratch = crate::helper_process::TemporaryDirectory::new("structural-glyphs").unwrap();
    let path = scratch.path().join("TestSans.glyphspackage");
    let GlyphsFont::Glyphs3(mut native) = GlyphsFont::load_str(SOURCE).unwrap() else {
        unreachable!()
    };
    native.axes.push(glyphslib::glyphs3::Axis {
        name: "Weight".into(),
        tag: "wght".into(),
        ..Default::default()
    });
    native.masters[0].axes_values = vec![400.0];
    let mut bold = native.masters[0].clone();
    bold.id = "m02".into();
    bold.name = "Bold".into();
    bold.axes_values = vec![900.0];
    native.masters.push(bold);
    for glyph in &mut native.glyphs {
        let mut layer = glyph.layers[0].clone();
        layer.layer_id = "m02".into();
        layer.width += 100.0;
        glyph.layers.push(layer);
    }
    GlyphsFont::Glyphs3(native).save(&path).unwrap();
    let info_file = path.join("fontinfo.plist");
    let raw = std::fs::read_to_string(&info_file).unwrap();
    std::fs::write(
        &info_file,
        raw.replacen('{', "{ opaqueVendorMeta = { nested = 42; };", 1),
    )
    .unwrap();
    let entries = crate::font::project::read_glyphspackage(&path).unwrap();
    let conversion = super::super::glyphs_import::open_package(&entries).unwrap();
    for file in conversion.files {
        let file_path = scratch.path().join(file.path);
        std::fs::create_dir_all(file_path.parent().unwrap()).unwrap();
        std::fs::write(&file_path, file.text).unwrap();
    }
    let ds_path = scratch.path().join("TestSans.designspace");
    let mut ds = DesignSpaceDocument::load(&ds_path).unwrap();
    let location = vec![Dimension {
        name: "Weight".into(),
        xvalue: Some(600.0),
        ..Default::default()
    }];
    ds.instances.push(Instance {
        stylename: Some("Semibold".into()),
        location: location.clone(),
        ..Default::default()
    });
    for source in &ds.sources {
        let ufo_path = scratch.path().join(&source.filename);
        let mut ufo = norad::Font::load(&ufo_path).unwrap();
        ufo.font_info.open_type_name_designer = Some("Design team".into());
        ufo.font_info.version_minor = Some(123);
        ufo.font_info.open_type_os2_typo_ascender = Some(870);
        if source.filename == "TestSans-Regular.ufo" {
            let mut intermediate = ufo.get_glyph("A").unwrap().clone();
            intermediate.width = 575.0;
            ufo.layers
                .new_layer("Intermediate")
                .unwrap()
                .insert_glyph(intermediate);
        }
        ufo.save(&ufo_path).unwrap();
    }
    ds.sources.push(Source {
        filename: "TestSans-Regular.ufo".into(),
        layer: Some("Intermediate".into()),
        location,
        ..Default::default()
    });
    ds.save(&ds_path).unwrap();
    let sources = super::super::foreign::read_working_copy(&ds_path).unwrap();
    let stage1 = scratch.path().join("Stage1.glyphspackage");
    write_back_document(&path, &sources, Some(&ds), &stage1).unwrap();
    let after = crate::font::project::read_glyphspackage(&stage1).unwrap();
    let stage2 = scratch.path().join("Stage2.glyphspackage");
    write_back_document(&stage1, &sources, Some(&ds), &stage2).unwrap();
    assert_eq!(
        crate::font::project::read_glyphspackage(&stage2).unwrap(),
        after
    );
    assert!(after["fontinfo.plist"].contains("opaqueVendorMeta"));
    let native = GlyphsFont::load_package_entries(&after).unwrap();
    let native = native.as_glyphs3().unwrap();
    assert_eq!(native.version.minor, 123);
    assert_eq!(native.instances.len(), 1);
    assert_eq!(native.instances[0].name, "Semibold");
    assert_eq!(native.instances[0].axes_values, [600.]);
    assert!(
        native.glyphs[0]
            .layers
            .iter()
            .any(|layer| layer.associated_master_id.as_deref() == Some("m01")
                && layer.width == 575.0)
    );
    let project = crate::font::project::Project::load(&stage2).unwrap();
    let compiled = project.compile().unwrap();
    assert_eq!(compiled.axis_tags, ["wght"]);
    let findings = fontspector::inspect(
        QaProfile::OpenType,
        vec![(
            fontspector::compiled_filename(&compiled.bytes),
            compiled.bytes.as_ref().clone(),
        )],
    )
    .unwrap();
    assert!(
        findings
            .iter()
            .any(|finding| finding.severity == Severity::Pass)
    );

    ds.sources.pop();
    ds.instances.clear();
    ds.save(&ds_path).unwrap();
    let ufo_path = scratch.path().join("TestSans-Regular.ufo");
    let mut ufo = norad::Font::load(&ufo_path).unwrap();
    ufo.layers.remove("Intermediate");
    ufo.save(&ufo_path).unwrap();
    let sources = super::super::foreign::read_working_copy(&ds_path).unwrap();
    let stage3 = scratch.path().join("Stage3.glyphspackage");
    write_back_document(&stage2, &sources, Some(&ds), &stage3).unwrap();
    let native = GlyphsFont::load_package_entries(
        &crate::font::project::read_glyphspackage(&stage3).unwrap(),
    )
    .unwrap();
    assert!(native.as_glyphs3().unwrap().instances.is_empty());
    assert!(
        native.as_glyphs3().unwrap().glyphs[0]
            .layers
            .iter()
            .all(|layer| layer.associated_master_id.is_none())
    );
}

const SOURCE: &str = r#"{
.appVersion = "3260";
.formatVersion = 3;
familyName = "Test Sans";
fontMaster = (
{
id = m01;
name = Regular;
}
);
glyphs = (
{
glyphname = A;
layers = (
{
layerId = m01;
shapes = (
{
closed = 1;
nodes = (
(100,0,l),
(0,0,l),
(50,100,l)
);
}
);
width = 500;
}
);
unicode = 65;
},
{
glyphname = B;
layers = (
{
layerId = m01;
hints = (
{
type = Stem;
}
);
width = 400;
}
);
unicode = 66;
}
);
unitsPerEm = 1000;
}
"#;

fn convert(tag: &str) -> (Glyphs3, Vec<WorkingSource>) {
    convert_source(tag, SOURCE)
}

fn convert_source(tag: &str, text: &str) -> (Glyphs3, Vec<WorkingSource>) {
    let GlyphsFont::Glyphs3(font) = GlyphsFont::load_str(text).unwrap() else {
        panic!("a Glyphs 3 source");
    };
    let files = super::super::glyphs_import::glyphs_to_ufo_files(text).unwrap();
    let scratch = crate::helper_process::TemporaryDirectory::new(tag).unwrap();
    let root = scratch.path();
    for file in &files.files {
        let path = root.join(&file.path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, &file.text).unwrap();
    }
    let sources =
        super::super::foreign::read_working_copy(&root.join("TestSans-Regular.ufo")).unwrap();
    (font, sources)
}

fn attributed_triangle() -> String {
    SOURCE
        .replace(
            "closed = 1;",
            "attr = { reviewPath = retained; }; closed = 1;",
        )
        .replace("(100,0,l)", "(100,0,l,{reviewNode = retained;})")
        .replace("(50,100,l)", "(50,100,l,{tip = retained;})")
}

#[test]
fn native_paths_survive_moves_rotation_second_save_and_undo() {
    use crate::font::history::HistoryDirection;
    use crate::font::project::Project;
    use crate::font::variable::GlyphLayerAddress;

    for extension in ["glyphs", "glyphspackage"] {
        let scratch = crate::helper_process::TemporaryDirectory::new("native-paths").unwrap();
        let file = scratch.path().join(format!("Triangle.{extension}"));
        let source = GlyphsFont::load_str(&attributed_triangle()).unwrap();
        source.save(&file).unwrap();
        let read = || {
            let font = GlyphsFont::load(&file).unwrap();
            let Shape::Path(path) = &font.as_glyphs3().unwrap().glyphs[0].layers[0].shapes[0]
            else {
                panic!("missing native path");
            };
            path.clone()
        };
        let mut expected = read();
        assert!(expected.attr.contains_key("reviewPath"));
        assert!(
            expected.nodes[0]
                .user_data
                .as_ref()
                .unwrap()
                .contains_key("reviewNode")
        );
        assert!(
            expected.nodes[2]
                .user_data
                .as_ref()
                .unwrap()
                .contains_key("tip")
        );

        let mut project = Project::load(&file).unwrap();
        let source = project.source_id(0).unwrap();
        let layer = project.document_source(source).unwrap().default_layer();
        let address = GlyphLayerAddress {
            glyph: "A".into(),
            layer,
        };
        let points: Vec<_> = project
            .document_layer("A", &address.layer)
            .unwrap()
            .contours()
            .next()
            .unwrap()
            .points()
            .map(|p| p.id())
            .collect();
        project
            .edit_document_layer("A", &address.layer, |draft| {
                draft.set_point_position(points[0], kurbo::Point::new(60.0, 100.0))?;
                Ok(())
            })
            .unwrap();
        project.save().unwrap();
        expected.nodes[2].x = 60.0;
        assert_eq!(read(), expected);

        let before = project.begin_document_layer_history(&address).unwrap();
        project
            .edit_document_layer("A", &address.layer, |draft| {
                draft.set_contour_start(points[1])?;
                draft.set_point_position(points[0], kurbo::Point::new(70.0, 100.0))?;
                Ok(())
            })
            .unwrap();
        project
            .record_document_layer_history(&address, before)
            .unwrap();
        project.save().unwrap();
        expected.nodes[2].x = 70.0;
        expected.nodes.rotate_left(1);
        assert_eq!(read(), expected);

        let before = project.begin_document_layer_history(&address).unwrap();
        project
            .edit_document_layer("A", &address.layer, |draft| {
                draft.set_point_position(points[1], kurbo::Point::new(110.0, 0.0))?;
                Ok(())
            })
            .unwrap();
        project
            .record_document_layer_history(&address, before)
            .unwrap();
        project.save().unwrap();
        expected.nodes[2].x = 110.0;
        assert_eq!(read(), expected);

        project
            .replay_document_layer_history(&address, HistoryDirection::Undo)
            .unwrap();
        project
            .replay_document_layer_history(&address, HistoryDirection::Undo)
            .unwrap();
        project.save().unwrap();
        expected.nodes[2].x = 100.0;
        expected.nodes.rotate_right(1);
        expected.nodes[2].x = 60.0;
        assert_eq!(read(), expected);
    }
}

#[test]
fn unsafe_deletion_saves_the_working_copy_and_leaves_the_original_intact() {
    let scratch = crate::helper_process::TemporaryDirectory::new("native-deletion").unwrap();
    let file = scratch.path().join("Triangle.glyphs");
    let original = attributed_triangle();
    std::fs::write(&file, &original).unwrap();
    let mut project = crate::font::project::Project::load(&file).unwrap();
    let source = project.source_id(0).unwrap();
    let layer = project.document_source(source).unwrap().default_layer();
    project
        .edit_document_layer("A", &layer, |draft| {
            let id = draft
                .view()
                .contours()
                .next()
                .unwrap()
                .points()
                .nth(1)
                .unwrap()
                .id();
            draft.delete_points(&[id])?;
            Ok(())
        })
        .unwrap();
    let error = project.save().unwrap_err().to_string();
    for part in [
        "could not save",
        "glyph A",
        "layer m01",
        "node userData",
        "path 0",
    ] {
        assert!(error.contains(part), "{error}");
    }
    assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
    assert!(project.is_modified());
    assert_eq!(
        project
            .document_layer("A", &layer)
            .unwrap()
            .contours()
            .next()
            .unwrap()
            .points()
            .count(),
        2
    );
}

#[test]
fn ambiguous_path_split_and_hinted_start_change_refuse_writeback() {
    let (mut font, mut sources) = convert_source("split", &attributed_triangle());
    let glyph = sources[0].font.get_glyph_mut("A").unwrap();
    let split = glyph.contours[0].points.split_off(2);
    glyph.contours.push(norad::Contour::new(split, None));
    let error = merge(&mut font, &sources, None).err().unwrap();
    assert!(
        error.contains("glyph A, layer m01") && error.contains("node userData"),
        "{error}"
    );

    let text = SOURCE.replace("shapes = (", "hints = ({ type = Stem; }); shapes = (");
    let (mut font, mut sources) = convert_source("hint-order", &text);
    let glyph = sources[0].font.get_glyph_mut("A").unwrap();
    glyph.contours[0].points.rotate_left(1);
    let error = merge(&mut font, &sources, None).err().unwrap();
    assert!(
        error.contains("glyph A, layer m01") && error.contains("hints"),
        "{error}"
    );
}

#[test]
fn changed_master_metric_preserves_overshoot_and_unedited_defaults() {
    let text = SOURCE
        .replace(
            "fontMaster = (",
            "metrics = ({ type = ascender; });\nfontMaster = (",
        )
        .replace(
            "id = m01;",
            "id = m01; metricValues = ({ pos = 820; over = 12; });",
        );
    let (mut font, mut sources) = convert_source("master-metric", &text);
    sources[0].font.font_info.ascender = Some(850.0);
    let changes = merge(&mut font, &sources, None).unwrap();
    assert!(changes.master_metrics);
    assert_eq!(font.metrics.len(), 1);
    assert_eq!(font.masters[0].metric_values[0].pos, 850.0);
    assert_eq!(font.masters[0].metric_values[0].over, 12.0);
}

#[test]
fn an_unedited_working_copy_changes_nothing() {
    let (mut font, sources) = convert("same");
    let original = font.clone();
    let changes = merge(&mut font, &sources, None).unwrap();
    assert_eq!(font, original);
    assert!(changes.glyphs.is_empty() && !changes.glyph_set && !changes.kerning);
}

#[test]
fn reserved_native_backup_names_survive_unrelated_working_copy_edits() {
    let text = SOURCE.replace("layerId = m01;\nshapes = (", "associatedMasterId = m01; layerId = stash; name = \"com.runebender.proposal.saved\"; width = 638; }, { layerId = m01;\nshapes = (");
    let (mut font, mut sources) = convert_source("reserved-backup", &text);
    let mut expected = font.clone();
    expected.glyphs[0].layers[1].width = 525.;
    sources[0]
        .font
        .default_layer_mut()
        .get_glyph_mut("A")
        .unwrap()
        .width = 525.;
    merge(&mut font, &sources, None).unwrap();
    assert_eq!(font, expected);
}

#[test]
fn legacy_package_combines_native_geometry_kerning_and_feature_edits() {
    let scratch = crate::helper_process::TemporaryDirectory::new("legacy-combined").unwrap();
    let stage = scratch.path().join("Test.glyphspackage");
    std::fs::create_dir_all(stage.join("glyphs")).unwrap();
    std::fs::write(
        stage.join("fontinfo.plist"),
        "{familyName = Test; unitsPerEm = 1000; fontMaster = ({id = m01; weightValue = 100;});}",
    )
    .unwrap();
    std::fs::write(stage.join("order.plist"), "(a)").unwrap();
    let path = stage.join("glyphs/a.glyph");
    std::fs::write(
        &path,
        r#"{
glyphname = a;
layers = ({
layerId = m01;
width = 500;
anchors = ({name = top; position = "{100, 200}"; opaque = keep;});
components = ({name = b;});
paths = ({closed = 1; nodes = ("0 0 LINE", "20 10 LINE", "0 20 LINE");});
});
}"#,
    )
    .unwrap();
    let source = GlyphsFont::load(&stage).unwrap();
    let GlyphsFont::Glyphs3(mut edited) = upgrade_source(source.clone()) else {
        unreachable!()
    };
    let GlyphsFont::Glyphs2(legacy) = source else {
        unreachable!()
    };
    let layer = &mut edited.glyphs[0].layers[0];
    layer.anchors[0].pos = (105., 203.);
    let Shape::Component(component) = &mut layer.shapes[0] else {
        unreachable!()
    };
    component.position = (2., 0.);
    let Shape::Path(contour) = &mut layer.shapes[1] else {
        unreachable!()
    };
    contour.nodes[0].x = 3.;
    edited
        .kerning
        .entry("m01".into())
        .or_default()
        .entry("a".into())
        .or_default()
        .insert("a".into(), -11.);
    edited.features.push(glyphslib::common::Feature {
        tag: "RBqa".into(),
        code: "pos a 7;".into(),
        ..Default::default()
    });
    let changes = Changes {
        glyphs: HashSet::from(["a".into()]),
        features: true,
        kerning: true,
        ..Default::default()
    };
    patch_legacy_package(&stage, legacy, &edited, &changes).unwrap();
    verify_legacy_package(&stage, &edited).unwrap();
    let info = std::fs::read_to_string(stage.join("fontinfo.plist")).unwrap();
    let info = Plist::parse(&info).unwrap();
    let features = info.get("features").unwrap().as_array().unwrap();
    assert_eq!(
        features[0].get("name").and_then(Plist::as_str),
        Some("RBqa")
    );
    let text = std::fs::read_to_string(path).unwrap();
    assert!(text.contains("opaque") && text.contains("keep"));
    assert!(!text.contains("shapes"));
}

#[test]
fn legacy_package_rejects_changes_hidden_by_older_fields() {
    let scratch = crate::helper_process::TemporaryDirectory::new("legacy-stage").unwrap();
    let stage = scratch.path().join("Test.glyphspackage");
    std::fs::create_dir_all(stage.join("glyphs")).unwrap();
    std::fs::write(
        stage.join("fontinfo.plist"),
        "{familyName = Test; unitsPerEm = 1000; fontMaster = ({id = m01; weightValue = 100;});}",
    )
    .unwrap();
    std::fs::write(stage.join("order.plist"), "(a)").unwrap();
    std::fs::write(stage.join("glyphs/a.glyph"), r#"{glyphname = a; layers = ({layerId = m01; width = 500; anchors = ({name = top; position = "{100, 200}"; pos = (105,203);});});}"#).unwrap();
    let GlyphsFont::Glyphs3(mut expected) = upgrade_source(GlyphsFont::load(&stage).unwrap())
    else {
        panic!("expected upgraded source")
    };
    verify_legacy_package(&stage, &expected).unwrap();
    let anchor = &mut expected.glyphs[0].layers[0].anchors[0];
    anchor.pos = (105., 203.);
    assert!(verify_legacy_package(&stage, &expected).is_err());
}

#[test]
fn legacy_spacing_preserves_original_instances_and_opaque_fields() {
    let scratch = crate::helper_process::TemporaryDirectory::new("legacy").unwrap();
    let path = scratch.path().join("Source.glyphs");
    let stage = scratch.path().join("New.glyphs");
    let text = r#"{familyName = Test; unitsPerEm = 1000; opaque = retained;
fontMaster = ({id = m01; weightValue = 100;});
instances = ({name = Regular; weightClass = Regular;});
glyphs = ({glyphname = A; unicode = 0041; layers = ({layerId = m01; width = 500;});});}"#;
    std::fs::write(&path, text).unwrap();
    let GlyphsFont::Glyphs3(mut before) = upgrade_source(GlyphsFont::load_str(text).unwrap())
    else {
        panic!("expected upgraded source")
    };
    let mut edited = before.clone();
    edited.glyphs[0].layers[0].width = 525.;
    assert!(write_legacy_widths(&path, &stage, &mut before, &edited).unwrap());
    let written = std::fs::read_to_string(&stage).unwrap();
    assert_eq!(
        written,
        text.replace("width = 500;", "width = 525;"),
        "legacy single-file width save must change only the edited width"
    );
    let actual = Plist::parse(&written).unwrap();
    let expected = Plist::parse(&text.replace("width = 500;", "width = 525;")).unwrap();
    assert!(same_native_value(&actual, &expected));
}

#[test]
fn legacy_single_file_combines_geometry_anchor_component_kerning_and_feature_edits() {
    let scratch = crate::helper_process::TemporaryDirectory::new("legacy-single").unwrap();
    let path = scratch.path().join("Source.glyphs");
    let stage = scratch.path().join("Edited.glyphs");
    let text = r#"{
familyName = Test;
opaqueTop = kept;
unitsPerEm = 1000;
fontMaster = (
{
id = m01;
weightValue = 100;
}
);
glyphs = (
{
glyphname = a;
layers = (
{
anchors = (
{
name = top;
opaque = keep;
position = "{100, 200}";
}
);
components = (
{
name = b;
}
);
layerId = m01;
paths = (
{
closed = 1;
nodes = (
"0 0 LINE",
"20 10 LINE",
"0 20 LINE"
);
}
);
width = 500;
}
);
},
{
glyphname = b;
userData = { note = verbatim; };
layers = (
{
layerId = m01;
width =   400;
}
);
}
);
}
"#;
    std::fs::write(&path, text).unwrap();
    let source = GlyphsFont::load(&path).unwrap();
    let GlyphsFont::Glyphs3(mut edited) = upgrade_source(source.clone()) else {
        unreachable!()
    };
    let GlyphsFont::Glyphs2(legacy) = source else {
        unreachable!()
    };
    let layer = &mut edited.glyphs[0].layers[0];
    layer.anchors[0].pos = (105., 203.);
    let Shape::Component(component) = &mut layer.shapes[0] else {
        unreachable!()
    };
    component.position = (2., 0.);
    let Shape::Path(contour) = &mut layer.shapes[1] else {
        unreachable!()
    };
    contour.nodes[0].x = 3.;
    edited
        .kerning
        .entry("m01".into())
        .or_default()
        .entry("a".into())
        .or_default()
        .insert("a".into(), -11.);
    edited.features.push(glyphslib::common::Feature {
        tag: "RBqa".into(),
        code: "pos a 7;".into(),
        ..Default::default()
    });
    let changes = Changes {
        glyphs: HashSet::from(["a".into()]),
        features: true,
        kerning: true,
        ..Default::default()
    };
    assert!(
        patch_legacy_single_file(&path, &stage, legacy, &edited, &changes).unwrap(),
        "single-file Glyphs 2 edit must patch in place without upgrading to Glyphs 3"
    );
    let written = std::fs::read_to_string(&stage).unwrap();
    assert!(!written.contains(".formatVersion = 3"));
    assert!(!written.contains("shapes ="));
    assert!(written.contains("opaqueTop = kept;"));
    assert!(written.contains("opaque = keep;"));
    assert!(written.contains("userData = { note = verbatim; };"));
    assert!(written.contains("width =   400;"));
    assert!(written.contains("\"3 0 LINE\""));
    assert!(written.contains("position = \"{105, 203}\";"));
    assert!(written.contains("name = RBqa;"));
}

#[test]
fn glyphs3_single_file_width_edit_changes_only_one_line() {
    let scratch = crate::helper_process::TemporaryDirectory::new("g3-minimal-diff").unwrap();
    let path = scratch.path().join("Source.glyphs");
    let stage = scratch.path().join("Edited.glyphs");
    let text = r#"{
.formatVersion = 3;
familyName = TestSans;
axes = (
{
name = Weight;
tag = wght;
}
);
customParameters = (
{
name = fsType;
value = (
);
}
);
fontMaster = (
{
axesValues = (
400
);
id = m01;
name = Regular;
}
);
glyphs = (
{
glyphname = A;
layers = (
{
layerId = m01;
shapes = (
{
closed = 1;
nodes = (
(0,0,l),
(100,0,l),
(50,100,l)
);
}
);
width = 500;
}
);
unicode = 65;
},
{
glyphname = B;
layers = (
{
layerId = m01;
width = 400;
}
);
unicode = 66;
}
);
unitsPerEm = 1000;
}
"#;
    std::fs::write(&path, text).unwrap();
    let (_, mut sources) = convert_source("g3-minimal", text);
    sources[0]
        .font
        .default_layer_mut()
        .get_glyph_mut("A")
        .unwrap()
        .width = 777.;
    write_back(&path, &sources, &stage).unwrap();
    let written = std::fs::read_to_string(&stage).unwrap();
    assert_eq!(
        written,
        text.replace("width = 500;", "width = 777;"),
        "Glyphs 3 single-file width edit must change only that single line"
    );
}

#[test]
fn spacing_write_preserves_native_numbers_and_unmodeled_fields() {
    let scratch = crate::helper_process::TemporaryDirectory::new("precision").unwrap();
    let path = scratch.path().join("Source.glyphs");
    let stage = scratch.path().join("New.glyphs");
    let text = SOURCE
        .replace("width = 400;", "width = 659.96078;")
        .replace("width = 500;", "exactNumber = 1.23456789; width = 500;")
        .replace(
            "unitsPerEm = 1000;",
            "opaque = retained; unitsPerEm = 1000;",
        );
    std::fs::write(&path, &text).unwrap();
    let (_, mut sources) = convert_source("precise-width", &text);
    sources[0]
        .font
        .default_layer_mut()
        .get_glyph_mut("A")
        .unwrap()
        .width = 525.;
    write_back(&path, &sources, &stage).unwrap();
    let actual = Plist::parse(&std::fs::read_to_string(&stage).unwrap()).unwrap();
    let expected = Plist::parse(&text.replace("width = 500;", "width = 525;")).unwrap();
    assert!(same_native_value(&actual, &expected));
}

#[test]
fn staged_axis_validation_rejects_extra_master_and_instance_coordinates() {
    let scratch = crate::helper_process::TemporaryDirectory::new("axis-count").unwrap();
    let stage = scratch.path().join("New.glyphs");
    let text = SOURCE
        .replace(
            "fontMaster = (",
            "axes = ({name = Weight; tag = wght;}, {name = Width; tag = wdth;}); fontMaster = (",
        )
        .replace("id = m01;", "id = m01; axesValues = (95,100);")
        .replace(
            "glyphs = (",
            "instances = ({name = Regular; axesValues = (110,100);}); glyphs = (",
        );
    std::fs::write(&stage, &text).unwrap();
    validate_staged_axes(&stage).unwrap();
    for (values, field) in [("95,100", "master m01"), ("110,100", "instance Regular")] {
        std::fs::write(&stage, text.replace(values, &format!("{values},0"))).unwrap();
        let error = validate_staged_axes(&stage).unwrap_err();
        assert!(error.contains(field), "{error}");
    }
}

#[test]
fn spacing_and_anchor_edits_preserve_glyphs_shape_and_anchor_records() {
    let text = SOURCE
        .replace(
            "layerId = m01;\nshapes = (",
            "layerId = m01;\nanchors = ({ name = top; pos = (50,100); locked = 1; userData = { note = kept; }; });\nshapes = ({ ref = B; locked = 1; },",
        )
        .replace("(100,0,l)", "(100,0,l,{ note = kept; })");
    let (mut font, mut sources) = convert_source("spacing-and-anchors", &text);
    let mut expected = font.clone();
    expected.glyphs[0].layers[0].width = 525.0;
    sources[0]
        .font
        .default_layer_mut()
        .get_glyph_mut("A")
        .unwrap()
        .width = 525.0;
    merge(&mut font, &sources, None).unwrap();
    assert_eq!(font, expected, "a width edit changes only the width");

    sources[0]
        .font
        .default_layer_mut()
        .get_glyph_mut("A")
        .unwrap()
        .anchors[0]
        .x = 60.0;
    expected.glyphs[0].layers[0].anchors[0].pos.0 = 60.0;
    merge(&mut font, &sources, None).unwrap();
    assert_eq!(font, expected, "moving top retains its lock and user data");
}

#[test]
fn backup_layers_open_as_ufo_layers_and_save_back_edited_added_and_deleted() {
    let text = SOURCE.replace(
        "layerId = m01;\nshapes = (",
        r#"associatedMasterId = m01;
layerId = "AAAA-1";
name = "Nov 15, 26 at 16:00";
shapes = (
{
closed = 1;
nodes = (
(200,0,l),
(0,0,l),
(100,200,l)
);
}
);
width = 620;
},
{
associatedMasterId = m01;
attr = { coordinates = (500); };
layerId = "BBBB-2";
name = "{500}";
width = 510;
},
{
layerId = m01;
shapes = ("#,
    );
    let (mut font, mut sources) = convert_source("backup", &text);
    let before = font.clone();

    // The backup layer is a UFO layer of the same name; the brace layer is not read.
    let ufo = &mut sources[0].font;
    let backup = ufo
        .layers
        .get("Nov 15, 26 at 16:00")
        .expect("the backup layer opens");
    assert_eq!(backup.get_glyph("A").unwrap().width, 620.0);
    assert!(ufo.layers.get("{500}").is_none());
    assert_eq!(ufo.default_layer().get_glyph("A").unwrap().width, 500.0);
    let changes = merge(&mut font, &sources, None).unwrap();
    assert_eq!(font, before, "an unedited backup layer changes nothing");
    assert!(changes.glyphs.is_empty());

    // Edit the backup layer, and add a second one, as the Layers panel does.
    let ufo = &mut sources[0].font;
    let mut edited = ufo
        .layers
        .get("Nov 15, 26 at 16:00")
        .unwrap()
        .get_glyph("A")
        .unwrap()
        .clone();
    edited.width = 640.0;
    ufo.layers
        .get_mut("Nov 15, 26 at 16:00")
        .unwrap()
        .insert_glyph(edited.clone());
    edited.width = 700.0;
    ufo.layers
        .new_layer("Wide sketch")
        .unwrap()
        .insert_glyph(edited);
    merge(&mut font, &sources, None).unwrap();
    let glyph = font.glyphs.iter().find(|glyph| glyph.name == "A").unwrap();
    let layer = |name: &str| {
        glyph
            .layers
            .iter()
            .find(|layer| layer.name.as_deref() == Some(name))
    };
    let backup = layer("Nov 15, 26 at 16:00").unwrap();
    assert_eq!(backup.width, 640.0);
    assert_eq!(
        backup.layer_id, "AAAA-1",
        "an edited layer keeps its identity"
    );
    let added = layer("Wide sketch").expect("a new UFO layer is added");
    assert_eq!(added.width, 700.0);
    assert_eq!(added.associated_master_id.as_deref(), Some("m01"));
    assert_ne!(added.layer_id, "m01");
    assert!(layer("{500}").is_some(), "the brace layer is left alone");
    let master = glyph
        .layers
        .iter()
        .find(|layer| layer.layer_id == "m01")
        .unwrap();
    assert_eq!(master.width, 500.0);

    // Deleting the UFO layer deletes the backup layer, and only that.
    sources[0].font.layers.remove("Nov 15, 26 at 16:00");
    merge(&mut font, &sources, None).unwrap();
    let glyph = font.glyphs.iter().find(|glyph| glyph.name == "A").unwrap();
    let names: Vec<_> = glyph
        .layers
        .iter()
        .filter_map(|l| l.name.as_deref())
        .collect();
    assert!(!names.contains(&"Nov 15, 26 at 16:00"), "{names:?}");
    assert!(
        names.contains(&"Wide sketch") && names.contains(&"{500}"),
        "{names:?}"
    );
}

#[test]
fn duplicate_backup_names_keep_their_own_identity_on_repeated_saves() {
    let text = SOURCE.replace(
        "layerId = m01;\nshapes = (",
        r#"associatedMasterId = m01; layerId = first; name = "Snapshot"; width = 620;
}, {
associatedMasterId = m01; layerId = second; name = "Snapshot"; width = 630;
}, {
associatedMasterId = m01; layerId = existing; name = "Snapshot (2)"; width = 640;
}, {
layerId = m01;
shapes = ("#,
    );
    let (mut font, mut sources) = convert_source("duplicate-backups", &text);
    let original = font.clone();
    merge(&mut font, &sources, None).unwrap();
    assert_eq!(
        font, original,
        "import aliases leave the source names intact"
    );

    let layers = &mut sources[0].font.layers;
    assert_eq!(
        layers
            .get("Snapshot (2)")
            .unwrap()
            .get_glyph("A")
            .unwrap()
            .width,
        640.
    );
    let second = layers
        .get_mut("Snapshot (3)")
        .unwrap()
        .get_glyph_mut("A")
        .unwrap();
    assert_eq!(second.width, 630.);
    second.width = 650.;
    let first = layers.remove("Snapshot").unwrap();

    let mut expected = original.clone();
    expected.glyphs[0]
        .layers
        .retain(|layer| layer.layer_id != "first");
    expected.glyphs[0].layers[0].width = 650.;
    for _ in 0..2 {
        merge(&mut font, &sources, None).unwrap();
        assert_eq!(font, expected, "only the edited and deleted layers change");
    }

    // Undoing a deletion also keeps the native name and ID.
    sources[0]
        .font
        .layers
        .new_layer("Snapshot")
        .unwrap()
        .insert_glyph(first.get_glyph("A").unwrap().clone());
    merge(&mut font, &sources, None).unwrap();
    let restored = font.glyphs[0]
        .layers
        .iter()
        .find(|layer| layer.layer_id == "first")
        .unwrap();
    assert_eq!(restored.name.as_deref(), Some("Snapshot"));
    assert_eq!(restored.width, 620.);
}

#[test]
fn skipped_glyphs_survive_but_deliberate_deletions_do_not() {
    let text = SOURCE.replace(
        "glyphs = (",
        r#"glyphs = (
{
glyphname = Alternate;
layers = ({ layerId = alternate; associatedMasterId = m01; width = 321;
hints = ({ type = Stem; }); });
},
{
glyphname = Broken;
layers = ({ layerId = m01; width = 123; shapes = ({ ref = Missing; }); });
},
{
glyphname = Composite;
layers = ({ layerId = m01; width = 400; shapes = ({ ref = B; }); });
},"#,
    );
    let (mut font, mut sources) = convert_source("skipped", &text);
    assert!(sources[0].font.get_glyph("Alternate").is_none());
    assert!(sources[0].font.get_glyph("Broken").is_none());
    assert!(sources[0].font.get_glyph("Composite").is_some());
    let before = font.clone();
    let changes = merge(&mut font, &sources, None).unwrap();
    assert_eq!(font, before);
    assert!(!changes.glyph_set);

    let layer = sources[0].font.default_layer_mut();
    layer.remove_glyph("B");
    layer.insert_glyph(norad::Glyph::new("New"));
    merge(&mut font, &sources, None).unwrap();
    assert!(!font.glyphs.iter().any(|glyph| glyph.name == "B"));
    assert!(font.glyphs.iter().any(|glyph| glyph.name == "New"));

    // Deleting the base on the previous save made Composite unimportable now,
    // but the original imported inventory still identifies its deletion.
    let layer = sources[0].font.default_layer_mut();
    layer.remove_glyph("Composite");
    layer.remove_glyph("New");
    merge(&mut font, &sources, None).unwrap();
    let names: Vec<_> = font
        .glyphs
        .iter()
        .map(|glyph| glyph.name.as_str())
        .collect();
    assert_eq!(names, ["Alternate", "Broken", "A"]);
    for name in ["Alternate", "Broken"] {
        assert_eq!(
            font.glyphs.iter().find(|glyph| glyph.name == name),
            before.glyphs.iter().find(|glyph| glyph.name == name)
        );
    }
}

#[test]
fn package_glyph_names_are_read_back() {
    assert_eq!(glyph_name_in("{\nglyphname = A;\n"), Some("A".into()));
    assert_eq!(
        glyph_name_in("{\nglyphname = \".notdef\";\n"),
        Some(".notdef".into())
    );
}

#[test]
fn edits_replace_only_their_layers() {
    let (mut font, mut sources) = convert("edit");
    let layer = sources[0].font.default_layer_mut();
    layer.get_glyph_mut("A").unwrap().width = 520.0;
    let mut c = norad::Glyph::new("C");
    c.width = 300.0;
    c.codepoints = ['C'].into_iter().collect();
    c.components.push(norad::Component::new(
        norad::Name::new("A").unwrap(),
        norad::AffineTransform {
            x_scale: -1.0,
            xy_scale: 0.0,
            yx_scale: 0.0,
            y_scale: 1.0,
            x_offset: 500.0,
            y_offset: 0.0,
        },
        None,
    ));
    layer.insert_glyph(c);
    layer.remove_glyph("B");
    merge(&mut font, &sources, None).unwrap();

    let names: Vec<_> = font
        .glyphs
        .iter()
        .map(|glyph| glyph.name.as_str())
        .collect();
    assert_eq!(names, ["A", "C"]);
    let a = &font.glyphs[0].layers[0];
    assert_eq!(a.width, 520.0);
    let Shape::Path(path) = &a.shapes[0] else {
        panic!("a path")
    };
    assert_eq!((path.nodes[2].x, path.nodes[2].y), (50.0, 100.0));
    let c = &font.glyphs[1];
    assert_eq!(c.unicode, [67]);
    assert!(c.export);
    let Shape::Component(component) = &c.layers[0].shapes[0] else {
        panic!("a component")
    };
    assert_eq!(
        (component.scale, component.position),
        ((-1.0, 1.0), (500.0, 0.0))
    );
    assert_eq!(c.layers[0].layer_id, "m01");
}

/// Glyphs 3 right-to-left kerning: reh is the first glyph of the pair and kerns with its
/// left side, so its left group is its first-side group.
const RTL_SOURCE: &str = r#"{
.appVersion = "3260";
.formatVersion = 3;
familyName = "Test Sans";
fontMaster = (
{
id = m01;
name = Regular;
}
);
glyphs = (
{
glyphname = "reh-ar";
kernLeft = reh;
layers = (
{
layerId = m01;
width = 400;
}
);
unicode = 1585;
},
{
glyphname = "alef-ar";
kernRight = alef;
layers = (
{
layerId = m01;
width = 200;
}
);
unicode = 1575;
},
{
glyphname = A;
kernLeft = A;
kernRight = A;
layers = (
{
layerId = m01;
width = 500;
}
);
unicode = 65;
}
);
kerningLTR = {
m01 = {
"@MMK_L_A" = {
"@MMK_R_A" = -20;
};
};
};
kerningRTL = {
m01 = {
"@MMK_R_reh" = {
"@MMK_L_alef" = -60;
};
};
};
unitsPerEm = 1000;
}"#;

/// The UFO kerning of a converted source, as (first, second, value).
fn ufo_pairs(text: &str) -> Vec<(String, String, f64)> {
    let files = super::super::glyphs_import::glyphs_to_ufo_files(text).unwrap();
    let kerning = files
        .files
        .iter()
        .find(|file| file.path == "TestSans-Regular.ufo/kerning.plist")
        .expect("a kerning plist");
    let value: plist::Dictionary = plist::from_bytes(kerning.text.as_bytes()).unwrap();
    let mut pairs = Vec::new();
    for (first, row) in value {
        for (second, value) in row.into_dictionary().unwrap() {
            pairs.push((first.clone(), second, value.as_real().unwrap()));
        }
    }
    pairs.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    pairs
}

#[test]
fn right_to_left_kerning_imports_and_writes_back() {
    // The import merges both tables, with the groups of a right-to-left glyph swapped.
    assert_eq!(
        ufo_pairs(RTL_SOURCE),
        [
            ("public.kern1.A".into(), "public.kern2.A".into(), -20.0),
            ("public.kern1.reh".into(), "public.kern2.alef".into(), -60.0),
        ]
    );
    let files = super::super::glyphs_import::glyphs_to_ufo_files(RTL_SOURCE).unwrap();
    let groups = files
        .files
        .iter()
        .find(|file| file.path == "TestSans-Regular.ufo/groups.plist")
        .unwrap();
    let groups: plist::Dictionary = plist::from_bytes(groups.text.as_bytes()).unwrap();
    let members = |group: &str| -> Vec<String> {
        groups
            .get(group)
            .and_then(|value| value.as_array())
            .map(|members| {
                members
                    .iter()
                    .filter_map(|member| member.as_string().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    };
    assert_eq!(members("public.kern1.reh"), ["reh-ar"]);
    assert_eq!(members("public.kern2.alef"), ["alef-ar"]);
    assert_eq!(members("public.kern2.reh"), Vec::<String>::new());

    // An unedited working copy changes nothing.
    let (mut font, sources) = convert_source("rtl-same", RTL_SOURCE);
    let original = font.clone();
    let changes = merge(&mut font, &sources, None).unwrap();
    assert_eq!(font, original);
    assert!(!changes.kerning);

    // An edited value stays right to left, a new pair of right-to-left glyphs goes to
    // `kerningRTL`, and a new Latin pair to `kerningLTR`.
    let (mut font, mut sources) = convert_source("rtl-edit", RTL_SOURCE);
    let name = |text: &str| norad::Name::new(text).unwrap();
    let kerning = &mut sources[0].font.kerning;
    kerning
        .get_mut(&name("public.kern1.reh"))
        .unwrap()
        .insert(name("public.kern2.alef"), -80.0);
    kerning
        .entry(name("reh-ar"))
        .or_default()
        .insert(name("alef-ar"), -10.0);
    kerning
        .entry(name("A"))
        .or_default()
        .insert(name("A"), -5.0);
    let changes = merge(&mut font, &sources, None).unwrap();
    assert!(changes.kerning);
    let table = |kerning: &BTreeMap<String, BTreeMap<String, BTreeMap<String, f32>>>| {
        kerning
            .get("m01")
            .into_iter()
            .flatten()
            .flat_map(|(first, row)| {
                row.iter()
                    .map(move |(second, value)| (first.clone(), second.clone(), *value))
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        table(&font.kerning_rtl),
        [
            ("@MMK_R_reh".to_owned(), "@MMK_L_alef".to_owned(), -80.0),
            ("reh-ar".to_owned(), "alef-ar".to_owned(), -10.0),
        ]
    );
    assert_eq!(
        table(&font.kerning),
        [
            ("@MMK_L_A".to_owned(), "@MMK_R_A".to_owned(), -20.0),
            ("A".to_owned(), "A".to_owned(), -5.0),
        ]
    );
    // The groups of the right-to-left glyph keep their sides.
    let reh = font
        .glyphs
        .iter()
        .find(|glyph| glyph.name == "reh-ar")
        .unwrap();
    assert_eq!(
        (reh.kern_left.as_deref(), reh.kern_right.as_deref()),
        (Some("reh"), None)
    );

    // The written file opens with the edited values.
    let scratch = crate::helper_process::TemporaryDirectory::new("rb-glyphs-rtl").unwrap();
    let path = scratch.path().join("font.glyphs");
    GlyphsFont::Glyphs3(font).save(&path).unwrap();
    let written = std::fs::read_to_string(&path).unwrap();
    assert_eq!(
        ufo_pairs(&written),
        [
            ("A".into(), "A".into(), -5.0),
            ("public.kern1.A".into(), "public.kern2.A".into(), -20.0),
            ("public.kern1.reh".into(), "public.kern2.alef".into(), -80.0),
            ("reh-ar".into(), "alef-ar".into(), -10.0),
        ]
    );
}

#[test]
fn master_background_layers_open_round_trip_add_edit_and_clear() {
    let source = r#"{
.formatVersion = 3;
familyName = BgDemo;
fontMaster = (
{
id = m0;
name = Regular;
}
);
glyphs = (
{
glyphname = A;
layers = (
{
background = {
anchors = ({ name = top; pos = (250,700); });
shapes = ({ closed = 1; nodes = ((10,20,l),(110,20,l),(110,220,l),(10,220,l)); });
};
layerId = m0;
shapes = ({ closed = 1; nodes = ((0,0,l),(100,0,l),(100,200,l),(0,200,l)); });
width = 600;
}
);
unicode = 65;
},
{
glyphname = B;
layers = (
{
layerId = m0;
shapes = ({ closed = 1; nodes = ((5,5,l),(85,5,l),(85,185,l),(5,185,l)); });
width = 580;
}
);
unicode = 66;
},
{
glyphname = C;
layers = (
{
background = {};
layerId = m0;
width = 500;
}
);
unicode = 67;
}
);
unitsPerEm = 1000;
}"#;
    let scratch = crate::helper_process::TemporaryDirectory::new("rb-glyphs-bg").unwrap();
    let path = scratch.path().join("BgDemo.glyphs");
    std::fs::write(&path, source).unwrap();

    let mut project = crate::font::project::Project::load(&path).unwrap();
    assert!(
        !project
            .import_warnings()
            .iter()
            .any(|warning| warning.contains("backgrounds")),
        "master backgrounds should not emit skipped-background warnings: {:?}",
        project.import_warnings()
    );
    let source_id = project.source_id(0).unwrap();
    let fg_layer = project.document_source(source_id).unwrap().default_layer();
    let (bg_layer, a_bg) = project
        .document_background_layer("A", source_id)
        .expect("A background imported into public.background");
    assert_eq!(bg_layer.name, "public.background");
    assert!(a_bg.codepoints().next().is_none());
    assert_eq!(a_bg.contours().count(), 1);
    assert_eq!(a_bg.anchors().count(), 1);
    assert!(project.document_background_layer("B", source_id).is_none());
    assert!(project.document_background_layer("C", source_id).is_none());

    // Add B's background from its foreground and clear A's background.
    assert!(
        project
            .copy_document_layer_to_background(&crate::font::variable::GlyphLayerAddress {
                glyph: "B".into(),
                layer: fg_layer.clone(),
            })
            .unwrap()
            .is_some()
    );
    assert!(
        project
            .clear_document_background("A", source_id)
            .unwrap()
            .is_some()
    );
    project.save().unwrap();

    // Verify written .glyphs file directly and via reopen.
    let saved = GlyphsFont::load(&path).unwrap();
    let GlyphsFont::Glyphs3(saved) = saved else {
        panic!("expected Glyphs 3");
    };
    let glyph_bg = |name: &str| {
        saved
            .glyphs
            .iter()
            .find(|glyph| glyph.name == name)
            .unwrap()
            .layers[0]
            .background
            .as_ref()
    };
    assert!(
        glyph_bg("A").is_none(),
        "cleared background should be removed"
    );
    let b_bg = glyph_bg("B").expect("copied background should be written back");
    assert_eq!(b_bg.shapes.len(), 1);
    assert_eq!(b_bg.width, 580.0);
    assert!(
        glyph_bg("C").is_some(),
        "untouched empty background on C should survive"
    );

    let reopened = crate::font::project::Project::load(&path).unwrap();
    let reopened_source = reopened.source_id(0).unwrap();
    assert!(
        reopened
            .document_background_layer("A", reopened_source)
            .is_none()
    );
    let (_, b_reopened) = reopened
        .document_background_layer("B", reopened_source)
        .expect("B background survives reopen");
    assert_eq!(b_reopened.contours().count(), 1);
    assert!(b_reopened.codepoints().next().is_none());
}

#[test]
fn glyphs_metrics_keys_import_edit_and_round_trip() {
    let source = r#"{
.formatVersion = 3;
familyName = MetricsKeyDemo;
fontMaster = ({ id = m0; name = Regular; });
glyphs = (
{
glyphname = H;
layers = ({ layerId = m0; shapes = ({ closed = 1; nodes = ((50,0,l),(150,0,l),(150,700,l),(50,700,l)); }); width = 600; });
unicode = 72;
},
{
glyphname = I;
layers = ({ layerId = m0; metricLeft = "=H"; metricRight = "=|H"; shapes = ({ closed = 1; nodes = ((10,0,l),(110,0,l),(110,700,l),(10,700,l)); }); width = 220; });
metricWidth = "=H/2";
unicode = 73;
}
);
unitsPerEm = 1000;
}"#;
    let scratch = crate::helper_process::TemporaryDirectory::new("rb-glyphs-mkeys").unwrap();
    let path = scratch.path().join("MetricsKeyDemo.glyphs");
    std::fs::write(&path, source).unwrap();

    let mut project = crate::font::project::Project::load(&path).unwrap();
    let source_id = project.source_id(0).unwrap();
    let layer = project.document_source(source_id).unwrap().default_layer();
    let view = project.document_layer("I", &layer).unwrap();
    assert_eq!(view.metrics_key(true).unwrap(), Some("=H"));
    assert_eq!(view.metrics_key(false).unwrap(), Some("=|H"));
    assert_eq!(view.width_metrics_key().unwrap(), Some("=H/2"));

    // Edit right metrics key and clear width metrics key, leaving left metrics key untouched.
    let address = crate::font::variable::GlyphLayerAddress {
        glyph: "I".into(),
        layer: layer.clone(),
    };
    let mut tx = project.begin_document_layer_transaction(&address).unwrap();
    tx.draft_mut()
        .set_metrics_key(false, Some("=H+10".into()))
        .unwrap();
    tx.draft_mut().set_width_metrics_key(None).unwrap();
    project
        .commit_document_layer_group("edit metrics keys", vec![tx])
        .unwrap();
    project.save().unwrap();

    let saved = GlyphsFont::load(&path).unwrap();
    let GlyphsFont::Glyphs3(saved) = saved else {
        panic!("expected Glyphs 3");
    };
    let i_glyph = saved.glyphs.iter().find(|g| g.name == "I").unwrap();
    assert_eq!(i_glyph.layers[0].metric_left.as_deref(), Some("=H"));
    assert_eq!(i_glyph.layers[0].metric_right.as_deref(), Some("=H+10"));
    assert_eq!(i_glyph.layers[0].metric_width, None);
}

#[test]
fn glyphs_corner_and_cap_components_import_edit_attach_and_round_trip() {
    let source = r#"{
.formatVersion = 3;
familyName = CornerExportDemo;
fontMaster = ({ id = m01; name = Regular; });
glyphs = (
{
export = 0;
glyphname = _corner.serif;
layers = ({ layerId = m01; shapes = ({ closed = 1; nodes = ((0,0,l),(40,0,l),(0,60,l)); }); width = 100; });
},
{
export = 0;
glyphname = _cap.flat;
layers = ({ layerId = m01; shapes = ({ closed = 1; nodes = ((0,0,l),(100,0,l),(50,30,l)); }); width = 100; });
},
{
glyphname = I;
layers = (
{
hints = (
{ type = Stem; },
{ name = _corner.serif; origin = (0, 3); scale = (-1, 1); type = Corner; }
);
layerId = m01;
shapes = ({ closed = 1; nodes = ((50,0,l),(150,0,l),(150,700,l),(50,700,l)); });
width = 200;
}
);
unicode = 73;
},
{
glyphname = H;
layers = (
{
hints = (
{ name = _corner.serif; origin = (0, 3); type = Corner; }
);
layerId = m01;
shapes = ({ closed = 1; nodes = ((50,0,l),(150,0,l),(150,700,l),(50,700,l)); });
width = 200;
}
);
unicode = 72;
}
);
unitsPerEm = 1000;
}"#;
    let scratch = crate::helper_process::TemporaryDirectory::new("rb-glyphs-corners").unwrap();
    let path = scratch.path().join("CornerExportDemo.glyphs");
    std::fs::write(&path, source).unwrap();

    let mut project = crate::font::project::Project::load(&path).unwrap();
    let source_id = project.source_id(0).unwrap();
    let layer = project.document_source(source_id).unwrap().default_layer();

    let imported_i = project
        .document_layer("I", &layer)
        .unwrap()
        .corner_components();
    assert_eq!(
        imported_i,
        vec![CornerComponent {
            name: "_corner.serif".into(),
            kind: CornerComponentKind::Corner,
            contour_index: 0,
            point_index: 0,
            scale: (-1.0, 1.0),
            alignment: CornerAlignment::Left,
        }]
    );

    let expected_i = vec![
        CornerComponent {
            name: "_corner.serif".into(),
            kind: CornerComponentKind::Corner,
            contour_index: 0,
            point_index: 0,
            scale: (1.0, 1.0),
            alignment: CornerAlignment::Right,
        },
        CornerComponent {
            name: "_cap.flat".into(),
            kind: CornerComponentKind::Cap,
            contour_index: 0,
            point_index: 1,
            scale: (1.0, 1.5),
            alignment: CornerAlignment::Center,
        },
    ];
    project
        .edit_document_layer("I", &layer, |draft| {
            draft.set_corner_components(&expected_i);
            Ok(())
        })
        .unwrap();

    // Rotate the start point of H, whose only hint is a Corner hint.
    let h_points: Vec<_> = project
        .document_layer("H", &layer)
        .unwrap()
        .contours()
        .next()
        .unwrap()
        .points()
        .map(|point| point.id())
        .collect();
    project
        .edit_document_layer("H", &layer, |draft| {
            draft.set_contour_start(h_points[1])?;
            Ok(())
        })
        .unwrap();
    project.save().unwrap();

    let saved = GlyphsFont::load(&path).unwrap();
    let GlyphsFont::Glyphs3(saved) = saved else {
        panic!("expected Glyphs 3");
    };
    let i_hints = &saved
        .glyphs
        .iter()
        .find(|glyph| glyph.name == "I")
        .unwrap()
        .layers[0]
        .hints;
    assert_eq!(i_hints.len(), 3);
    assert_eq!(i_hints[0].get("type").and_then(Plist::as_str), Some("Stem"));
    assert_eq!(
        i_hints[1].get("type").and_then(Plist::as_str),
        Some("Corner")
    );
    assert_eq!(
        i_hints[1].get("name").and_then(Plist::as_str),
        Some("_corner.serif")
    );
    assert_eq!(
        i_hints[1].get("origin"),
        Some(&Plist::Array(vec![Plist::Integer(0), Plist::Integer(3)]))
    );
    assert_eq!(i_hints[1].get("scale"), None);
    assert_eq!(i_hints[1].get("options").and_then(Plist::as_i64), Some(1));
    assert_eq!(i_hints[2].get("type").and_then(Plist::as_str), Some("Cap"));
    assert_eq!(
        i_hints[2].get("name").and_then(Plist::as_str),
        Some("_cap.flat")
    );
    assert_eq!(
        i_hints[2].get("origin"),
        Some(&Plist::Array(vec![Plist::Integer(0), Plist::Integer(0)]))
    );
    assert_eq!(
        i_hints[2].get("scale"),
        Some(&Plist::Array(vec![Plist::Integer(1), Plist::Float(1.5)]))
    );
    assert_eq!(i_hints[2].get("options").and_then(Plist::as_i64), Some(2));

    let h_hints = &saved
        .glyphs
        .iter()
        .find(|glyph| glyph.name == "H")
        .unwrap()
        .layers[0]
        .hints;
    assert_eq!(h_hints.len(), 1);
    assert_eq!(
        h_hints[0].get("type").and_then(Plist::as_str),
        Some("Corner")
    );

    let mut reopened = crate::font::project::Project::load(&path).unwrap();
    let reopened_source = reopened.source_id(0).unwrap();
    let reopened_layer = reopened
        .document_source(reopened_source)
        .unwrap()
        .default_layer();
    assert_eq!(
        reopened
            .document_layer("I", &reopened_layer)
            .unwrap()
            .corner_components(),
        expected_i
    );

    // Clearing all corner components preserves existing Stem hints.
    reopened
        .edit_document_layer("I", &reopened_layer, |draft| {
            draft.set_corner_components(&[]);
            Ok(())
        })
        .unwrap();
    reopened.save().unwrap();

    let saved_after_clear = GlyphsFont::load(&path).unwrap();
    let GlyphsFont::Glyphs3(saved_after_clear) = saved_after_clear else {
        panic!("expected Glyphs 3");
    };
    let cleared_hints = &saved_after_clear
        .glyphs
        .iter()
        .find(|glyph| glyph.name == "I")
        .unwrap()
        .layers[0]
        .hints;
    assert_eq!(cleared_hints.len(), 1);
    assert_eq!(
        cleared_hints[0].get("type").and_then(Plist::as_str),
        Some("Stem")
    );
}
