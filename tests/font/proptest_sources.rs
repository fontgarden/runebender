// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Bounded generators exercise editable-source round trips and interpolation invariants.

use std::fs;

use proptest::prelude::*;
use runebender::font::persistence::memory::designspace_from_str;
use runebender::font::var_model::{Location, VariationModel};
use runebender::formats::{fontra, glyphs_import, svg};
use runebender::text::shape::{ShapingFont, ShapingGlyph, ShapingSource};
use serde_json::json;

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    #[test]
    fn malformed_source_fragments_do_not_panic(
        fragment in proptest::collection::vec(prop_oneof![
            Just("<".to_owned()),
            Just("=".to_owned()),
            Just("(".to_owned()),
            Just("\"".to_owned()),
            "[[:alnum:][:space:]]{0,8}",
        ], 0..64),
    ) {
        let fragment = fragment.concat();
        let scene = format!(r#"<svg><path d="{fragment}"/></svg>"#);
        let _ = svg::svg_to_contours(&scene, 800.0, -200.0);
        let _ = norad::Glyph::parse_raw(fragment.as_bytes());
        let _ = designspace_from_str(&fragment);
        let _ = glyphs_import::glyphs_to_ufo_files(&fragment);
        let _ = plist::from_bytes::<plist::Value>(fragment.as_bytes());
        let source = ShapingSource {
            units_per_em: 1000.0,
            glyphs: vec![ShapingGlyph {
                name: "A".into(),
                advance: 500.0,
                height: 0.0,
                unicodes: vec![65],
            }],
            features: fragment,
        };
        let _ = ShapingFont::build(&source);
    }

    #[test]
    fn glif_geometry_survives_ufo_and_nufo_loading(
        width in 1_u16..4000,
        x in -800_i16..800,
        y in 1_i16..1600,
    ) {
        let xml = format!(r#"<glyph name="sample" format="2"><advance width="{width}"/><outline><contour>
            <point x="0" y="0" type="line"/><point x="{x}" y="{y}" type="line"/>
            <point x="{width}" y="0" type="line"/></contour></outline></glyph>"#);
        let glyph = norad::Glyph::parse_raw(xml.as_bytes()).unwrap();
        let round_trip = norad::Glyph::parse_raw(&glyph.encode_xml().unwrap()).unwrap();
        prop_assert_eq!(&round_trip, &glyph);
        let mut font = norad::Font::new();
        font.default_layer_mut().insert_glyph(glyph.clone());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("samples.nufo");
        font.save(&path).unwrap();
        let loaded = norad::Font::load(&path).unwrap();
        prop_assert_eq!(loaded.get_glyph("sample"), Some(&glyph));
        let neural = nufo::Source::load(&path).unwrap();
        prop_assert_eq!(&neural.canvases[0].contours[0], &nufo::contour_path(&glyph.contours[0]));
        let markup = format!(r#"<svg><path d="M0 0 L{x} {y} L{width} 0 Z"/></svg>"#);
        prop_assert_eq!(svg::svg_to_contours(&markup, 800., -200.).unwrap().len(), 1);
    }

    #[test]
    fn designspace_and_variation_reproduce_their_masters(
        high in 401_u16..999,
        a in -400_i16..400,
        b in -400_i16..400,
        tick in 0_u16..=256,
    ) {
        let xml = format!(r#"<designspace format="5.0">
          <axes><axis name="Weight" tag="wght" minimum="400" default="400" maximum="{high}"/></axes>
          <sources><source filename="A.ufo"><location><dimension name="Weight" xvalue="400"/></location></source>
          <source filename="B.ufo"><location><dimension name="Weight" xvalue="{high}"/></location></source></sources></designspace>"#);
        let design = designspace_from_str(&xml).unwrap();
        prop_assert_eq!(design.sources.len(), 2);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Sample.designspace");
        design.save(&path).unwrap();
        prop_assert_eq!(design, designspace_from_str(&fs::read_to_string(path).unwrap()).unwrap());
        let location = |value| Location::from([("Weight".into(), value)]);
        let model = VariationModel::new(&[location(0.), location(1.)]).unwrap();
        let values = [vec![f64::from(a)], vec![f64::from(b)]];
        let t = f64::from(tick) / 256.;
        let actual = model.interpolate(&values, &location(t)).unwrap()[0];
        prop_assert!((actual - (f64::from(a) + t * (f64::from(b) - f64::from(a)))).abs() < 1e-8);
    }

    #[test]
    fn glyphs_and_fontra_agree_on_an_edited_advance(width in 100_u16..2400) {
        let glyphs = format!(r#"{{.formatVersion = 3; familyName = Sample; unitsPerEm = 1000;
          fontMaster = ({{id = M1; name = Regular;}}); glyphs = ({{glyphname = A; unicode = 65;
          layers = ({{layerId = M1; width = {width};}});}});}}"#);
        let glyphs = glyphs_import::glyphs_to_ufo_files(&glyphs).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("glyphs")).unwrap();
        let metadata = json!({
            "unitsPerEm": 1000,
            "fontInfo": {"familyName": "Sample"},
            "sources": {"m": {"name": "Regular", "location": {}}}
        });
        fs::write(root.join("font-data.json"), metadata.to_string()).unwrap();
        fs::write(root.join("glyph-info.csv"), "glyph name;code points\nA;U+0041\n").unwrap();
        let glyph = json!({
            "name": "A",
            "sources": [{"name": "Regular", "layerName": "m", "location": {}, "locationBase": "m"}],
            "layers": {"m": {"glyph": {"xAdvance": width}}}
        });
        fs::write(root.join("glyphs/A^1.json"), glyph.to_string()).unwrap();
        let fontra = fontra::to_ufo_files(root).unwrap();
        for conversion in [glyphs, fontra] {
            let a = conversion.files.iter()
                .filter(|file| file.path.ends_with(".glif"))
                .map(|file| norad::Glyph::parse_raw(file.text.as_bytes()).unwrap())
                .find(|g| g.name().as_str() == "A")
                .unwrap();
            prop_assert_eq!(a.width, f64::from(width));
            prop_assert!(a.codepoints.contains('A'));
        }
    }

    #[test]
    fn feature_substitutions_keep_the_cluster_and_destination_width(width in 100_u16..1800) {
        let font = ShapingFont::build(&ShapingSource {
            units_per_em: 1000.,
            glyphs: [(".notdef", None, 500.), ("A", Some(65), 500.), ("A.alt", None, f64::from(width))]
                .into_iter()
                .map(|(name, codepoint, advance)| ShapingGlyph {
                    name: name.into(),
                    advance,
                height: 0.0,
                    unicodes: codepoint.into_iter().collect(),
                })
                .collect(),
            features: "feature salt { sub A by A.alt; } salt;".into(),
        }).unwrap();
        let glyphs = font.shape_with_features("A", false, &[("salt".into(), true)]).unwrap();
        prop_assert_eq!(glyphs.len(), 1);
        prop_assert_eq!(font.glyph_name(glyphs[0].glyph_id), Some("A.alt"));
        prop_assert_eq!((glyphs[0].cluster, glyphs[0].x_advance), (0, f64::from(width)));
    }
}
