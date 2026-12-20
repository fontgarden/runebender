// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The command line as a script sees it: JSON out, exit codes in.
//!
//! The tests use the synthetic font in `tests/fixtures/core`.
//! Two tests need a full font and are gated on `integration-fonts`.
//! They use the Virtua Grotesk fixture next to this checkout, or `$RUNEBENDER_TEST_FONTS`.
//! Each test copies its font into a fresh temporary directory, so nothing edits a fixture.

#[cfg(feature = "integration-fonts")]
#[path = "../support/virtua.rs"]
mod virtua;

use std::path::{Path, PathBuf};
use std::process::Command;

/// The family name of the core fixture.
const FAMILY: &str = "Runebender Core Fixture";

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/core/Core-Regular.ufo")
}

/// The file of one glyph in the default layer of a UFO.
fn glif_path(ufo: &Path, glyph: &str) -> PathBuf {
    let font = norad::Font::load(ufo).expect("loads");
    let layer = font.default_layer();
    ufo.join(layer.path())
        .join(layer.get_path(glyph).expect("the glyph has a file"))
}

fn copy_dir(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).expect("create");
    for entry in std::fs::read_dir(src).expect("read") {
        let entry = entry.expect("entry");
        let target = dst.join(entry.file_name());
        if entry.file_type().expect("type").is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).expect("copy");
        }
    }
}

/// A directory under the system temp dir that goes away when the
/// test drops it.
struct Scratch(PathBuf);

impl Scratch {
    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A private copy of a font source, in a directory that goes away with the test.
fn scratch_copy(source: &Path) -> (Scratch, PathBuf) {
    static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("runebender-cli-test-{}-{n}", std::process::id()));
    let copy = dir.join(
        match source.extension().and_then(|extension| extension.to_str()) {
            Some(extension) => format!("Font.{extension}"),
            None => "Font".to_owned(),
        },
    );
    copy_dir(source, &copy);
    (Scratch(dir), copy)
}

/// A private copy of the core fixture.
fn scratch_ufo() -> (Scratch, PathBuf) {
    scratch_copy(&fixture())
}

/// A private copy of the Virtua Grotesk regular master.
#[cfg(feature = "integration-fonts")]
fn scratch_virtua() -> (Scratch, PathBuf) {
    scratch_copy(&virtua::dir().join("VirtuaGrotesk-Regular.ufo"))
}

fn run(args: &[&str]) -> (i32, serde_json::Value) {
    let output = Command::new(env!("CARGO_BIN_EXE_runebender"))
        .arg("--json")
        .args(args)
        .output()
        .expect("the binary runs");
    let code = output.status.code().expect("an exit code");
    if code != 0 && !output.stderr.is_empty() {
        // The harness shows this only when the test fails.
        eprintln!(
            "runebender {args:?} exited with {code}:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let value = stdout
        .lines()
        .last()
        .and_then(|line| serde_json::from_str(line).ok())
        .unwrap_or(serde_json::Value::Null);
    (code, value)
}

#[cfg(feature = "integration-fonts")]
#[test]
fn info_reports_the_font_as_json() {
    let (_dir, ufo) = scratch_virtua();
    let (code, out) = run(&["info", ufo.to_str().expect("utf8")]);
    assert_eq!(code, 0);
    assert_eq!(out["ok"], true);
    assert_eq!(out["family"], "Virtua Grotesk");
    assert_eq!(out["unitsPerEm"], 1024.0);
    assert!(out["glyphs"].as_u64().expect("count") > 100);
    assert_eq!(out["proposals"].as_array().expect("list").len(), 0);
}

#[test]
fn a_bad_path_is_a_usage_error() {
    let (code, out) = run(&["info", "/nowhere/Nothing.ufo"]);
    assert_eq!(code, 2);
    assert_eq!(out["ok"], false);
}

/// A source that loads and does not compile is a failure, not a mistake in the command.
#[test]
fn a_font_that_does_not_compile_is_a_failure() {
    let (dir, ufo) = scratch_ufo();
    std::fs::write(
        ufo.join("features.fea"),
        "feature liga {\n sub nosuchglyph by A;\n} liga;\n",
    )
    .expect("write features");
    let out = dir.0.join("Font.ttf");
    let (code, result) = run(&[
        "compile",
        ufo.to_str().expect("utf8"),
        "--out",
        out.to_str().expect("utf8"),
    ]);
    assert_eq!(code, 4, "{result}");
    assert_eq!(result["ok"], false);
    let error = &result["error"];
    assert!(
        error["message"].as_str().unwrap().contains("nosuchglyph"),
        "{error}"
    );
    assert!(error["message"].as_str().unwrap().contains('\n'), "{error}");
    assert!(
        !error["diagnostics"].as_array().unwrap().is_empty(),
        "{error}"
    );
    assert!(!out.exists(), "nothing is written for a failed compile");
    std::fs::write(&out, b"existing export").unwrap();
    let (code, _) = run(&[
        "compile",
        ufo.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
    ]);
    assert_eq!(code, 4);
    assert_eq!(std::fs::read(&out).unwrap(), b"existing export");
    // A missing source is still a usage error.
    let (code, _) = run(&[
        "compile",
        "/nowhere/Nothing.ufo",
        "--out",
        out.to_str().expect("utf8"),
    ]);
    assert_eq!(code, 2);
}

#[cfg(unix)]
#[test]
fn compiled_font_uses_the_process_umask() {
    use std::os::unix::fs::PermissionsExt as _;

    let (dir, ufo) = scratch_ufo();
    let out = dir.path().join("Font.ttf");
    let result = Command::new("sh")
        .args(["-c", "umask 027\nexec \"$@\"", "sh"])
        .arg(env!("CARGO_BIN_EXE_runebender"))
        .arg("compile")
        .arg(&ufo)
        .arg("--out")
        .arg(&out)
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    let mode = std::fs::metadata(out).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o640);
}

#[test]
fn compiles_a_named_static_instance_as_woff2() {
    use skrifa::MetadataProvider as _;
    use skrifa::raw::TableProvider as _;

    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/core/Core.designspace");
    let (scratch, _) = scratch_ufo();
    let path = scratch.path().join("Medium.woff2");
    let (code, output) = run(&[
        "compile",
        source.to_str().unwrap(),
        "--out",
        path.to_str().unwrap(),
        "--instance",
        "Medium",
    ]);
    assert_eq!(code, 0, "{output}");
    let bytes = wuff::decompress_woff2(&std::fs::read(path).unwrap()).unwrap();
    let font = skrifa::FontRef::new(&bytes).unwrap();
    assert!(font.fvar().is_err());
    assert_eq!(font.os2().unwrap().us_weight_class(), 500);
    assert_eq!(
        font.localized_strings(skrifa::string::StringId::TYPOGRAPHIC_SUBFAMILY_NAME)
            .english_or_first()
            .map(|name| name.to_string())
            .as_deref(),
        Some("Medium"),
    );
}

#[test]
fn static_exports_apply_designspace_cross_axis_mappings_without_opening_the_project() {
    use skrifa::{MetadataProvider as _, raw::TableProvider as _};

    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/core");
    let (scratch, sources) = scratch_copy(&source);
    let designspace = sources.join("Core.designspace");
    let original = std::fs::read_to_string(&designspace).unwrap();
    let with_width = original
        .replace(
            "</axes>",
            r#"<axis name="Width" tag="wdth" minimum="100" default="100" maximum="200"/></axes>"#,
        )
        .replace(
            "<sources>",
            r#"<rules><rule name="lighter weight">
            <conditionset><condition name="Weight" maximum="575"/></conditionset>
            <sub name="A" with="V"/>
        </rule></rules><sources>"#,
        );
    let mapped = with_width
        .replace(
            "</axes>",
            r#"<mappings><mapping>
                <input><dimension name="Weight" xvalue="700"/><dimension name="Width" xvalue="200"/></input>
                <output><dimension name="Weight" xvalue="550"/></output>
            </mapping></mappings></axes>"#,
        )
        .replace(
            r#"<instance name="Bold" stylename="Bold"><location><dimension name="Weight" xvalue="700"/></location>"#,
            r#"<instance name="Bold" stylename="Bold"><location><dimension name="Weight" xvalue="700"/><dimension name="Width" xvalue="200"/></location>"#,
        );
    std::fs::write(&designspace, &mapped).unwrap();
    let flat = sources.join("Flat.designspace");
    std::fs::write(&flat, with_width).unwrap();
    let named = scratch.path().join("Named.ttf");
    let explicit = scratch.path().join("Explicit.ttf");
    let baseline = scratch.path().join("Expected.ttf");
    for (source, path, location) in [
        (&designspace, &named, "Bold"),
        (&designspace, &explicit, "Weight=1,Width=1"),
        (&flat, &baseline, "Weight=0.5,Width=1"),
    ] {
        let (code, result) = run(&[
            "compile",
            source.to_str().unwrap(),
            "--out",
            path.to_str().unwrap(),
            "--instance",
            location,
        ]);
        assert_eq!(code, 0, "{result}");
    }
    let bytes = [&named, &explicit, &baseline].map(|path| std::fs::read(path).unwrap());
    let fonts = bytes
        .each_ref()
        .map(|bytes| skrifa::FontRef::new(bytes).unwrap());
    assert_eq!(fonts[0].os2().unwrap().us_weight_class(), 700);
    assert!(fonts[0].fvar().is_err());
    let advance = |font: &skrifa::FontRef<'_>| {
        let id = font.charmap().map('A').unwrap();
        font.hmtx().unwrap().advance(id).unwrap()
    };
    assert_eq!(advance(&fonts[0]), advance(&fonts[2]));
    assert_eq!(advance(&fonts[1]), advance(&fonts[2]));
    for bytes in bytes {
        let shaper = runebender::text::shape::ShapingFont::from_bytes(bytes).unwrap();
        let glyphs = shaper.shape("A", false).unwrap();
        assert_eq!(shaper.glyph_name(glyphs[0].glyph_id), Some("V"));
    }

    let config = sources.join("config.yaml");
    std::fs::write(
        &config,
        "sources: [Core.designspace]\nbuildVariable: false\nbuildOTF: false\nbuildWebfont: false\nautohintTTF: false\n",
    ).unwrap();
    let batch = scratch.path().join("StaticFamily");
    let (code, result) = run(&[
        "export",
        "--config",
        config.to_str().unwrap(),
        "--out",
        batch.to_str().unwrap(),
    ]);
    assert_eq!(code, 0, "{result}");
    assert_eq!(std::fs::read_dir(batch.join("ttf")).unwrap().count(), 4);

    let published = scratch.path().join("Variable.ttf");
    let (code, result) = run(&[
        "compile",
        designspace.to_str().unwrap(),
        "--out",
        published.to_str().unwrap(),
    ]);
    assert_eq!(code, 0, "{result}");
    let variable_bytes = std::fs::read(&published).unwrap();
    let variable_font = skrifa::FontRef::new(&variable_bytes).unwrap();
    let fvar = variable_font.fvar().unwrap();
    let avar = variable_font.avar().unwrap();
    assert_eq!(avar.version().major, 2);
    assert!(avar.var_store().is_some());
    let mut normalized = [skrifa::raw::types::F2Dot14::ZERO; 2];
    fvar.user_to_normalized(
        Some(&avar),
        [
            (
                skrifa::Tag::new(b"wght"),
                skrifa::raw::types::Fixed::from_f64(700.0),
            ),
            (
                skrifa::Tag::new(b"wdth"),
                skrifa::raw::types::Fixed::from_f64(200.0),
            ),
        ],
        &mut normalized,
    );
    assert!(
        (normalized[0].to_f64() - 0.5).abs() < 1e-3,
        "expected wght to remap to 0.5, got {}",
        normalized[0].to_f64()
    );
    assert!(
        (normalized[1].to_f64() - 1.0).abs() < 1e-3,
        "expected wdth to stay at 1.0, got {}",
        normalized[1].to_f64()
    );
    assert_eq!(std::fs::read_to_string(designspace).unwrap(), mapped);
}

#[test]
fn exports_duplicate_display_names_with_distinct_postscript_names() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/core");
    let (scratch, sources) = scratch_copy(&source);
    let designspace = sources.join("Core.designspace");
    let contents = std::fs::read_to_string(&designspace)
        .unwrap()
        .replace(
            r#"name="Medium" stylename="Medium""#,
            r#"name="Medium" stylename="Shared" postscriptfontname="Core-Medium""#,
        )
        .replace(
            r#"name="Semibold" stylename="Semibold""#,
            r#"name="Semibold" stylename="Shared" postscriptfontname="Core-Semibold""#,
        );
    std::fs::write(designspace, contents).unwrap();
    let config = sources.join("config.yaml");
    std::fs::write(&config, "sources: [Core.designspace]\nbuildVariable: false\nbuildOTF: false\nbuildWebfont: false\nautohintTTF: false\n").unwrap();
    let output = scratch.path().join("StaticFamily");
    let (code, result) = run(&[
        "export",
        "--config",
        config.to_str().unwrap(),
        "--out",
        output.to_str().unwrap(),
    ]);
    assert_eq!(code, 0, "{result}");
    for name in ["Core-Medium", "Core-Semibold"] {
        assert!(output.join(format!("ttf/{name}.ttf")).is_file(), "{result}");
    }
}

#[test]
fn exports_the_named_static_family_and_woff2_companions() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/core");
    let (scratch, sources) = scratch_copy(&source);
    let config = sources.join("config.yaml");
    std::fs::write(&config, "sources: [Core.designspace]\nbuildVariable: false\nbuildOTF: false\nbuildWebfont: true\nautohintTTF: false\n").unwrap();
    let output = scratch.path().join("StaticFamily");
    let (code, result) = run(&[
        "export",
        "--config",
        config.to_str().unwrap(),
        "--out",
        output.to_str().unwrap(),
    ]);
    assert_eq!(code, 0, "{result}");
    assert_eq!(std::fs::read_dir(output.join("ttf")).unwrap().count(), 4);
    assert_eq!(
        std::fs::read_dir(output.join("webfonts")).unwrap().count(),
        4
    );
}

#[test]
fn reports_google_fonts_qa_for_staged_family_binaries() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/core");
    let (scratch, sources) = scratch_copy(&source);
    let config = sources.join("config.yaml");
    std::fs::write(&config, "sources: [Core-Regular.ufo]\nbuildVariable: false\nbuildOTF: false\nbuildWebfont: false\nautohintTTF: false\n").unwrap();
    let output = scratch.path().join("QaFamily");
    let (code, result) = run(&[
        "export",
        "--config",
        config.to_str().unwrap(),
        "--out",
        output.to_str().unwrap(),
        "--qa",
    ]);
    let passed = result["passed"]
        .as_bool()
        .unwrap_or_else(|| panic!("{result}"));
    assert_eq!(code, if passed { 0 } else { 4 }, "{result}");
    let findings = result["qa"]["findings"].as_array().unwrap();
    assert!(
        findings.iter().any(|finding| finding["id"]
            .as_str()
            .is_some_and(|id| id.starts_with("googlefonts/"))),
        "{result}"
    );
    assert!(
        !findings
            .iter()
            .any(|finding| finding["id"] == "fontspector" && finding["severity"] == "error"),
        "{result}"
    );
    let file = result["files"][0].as_str().unwrap();
    assert!(Path::new(file).is_file());
}

#[test]
fn exports_configured_variable_and_single_source_static_families() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/core");
    let (scratch, sources) = scratch_copy(&source);
    let config = sources.join("config.yaml");
    for (source, build_settings, subdirectory, variable) in [
        ("Core.designspace", "buildStatic: false\n", "variable", true),
        (
            "Core-Regular.ufo",
            "buildVariable: false\nbuildOTF: false\nbuildWebfont: false\nautohintTTF: false\n",
            "ttf",
            false,
        ),
    ] {
        std::fs::write(
            &config,
            format!(
                "sources: [{source}]\nfamilyName: Native Test\naxisOrder: [wght]\n{build_settings}"
            ),
        )
        .unwrap();
        let output = scratch.path().join(format!("build-{subdirectory}"));
        let args = [
            "export",
            "--config",
            config.to_str().unwrap(),
            "--out",
            output.to_str().unwrap(),
        ];
        let (code, result) = run(&args);
        assert_eq!(code, 0, "{result}");
        let [file] = result["files"].as_array().unwrap().as_slice() else {
            panic!("expected one compiled font: {result}");
        };
        let file = Path::new(file.as_str().unwrap());
        assert_eq!(
            file.parent().unwrap(),
            output.canonicalize().unwrap().join(subdirectory)
        );
        let bytes = std::fs::read(file).unwrap();
        use skrifa::MetadataProvider as _;
        let font = skrifa::FontRef::new(&bytes).unwrap();
        assert_eq!(!font.axes().is_empty(), variable);
        assert_eq!(
            font.localized_strings(skrifa::string::StringId::FAMILY_NAME)
                .english_or_first()
                .unwrap()
                .chars()
                .collect::<String>(),
            "Native Test"
        );

        assert_eq!(
            run(&args).0,
            2,
            "a second export must preserve the first one"
        );
        assert_eq!(std::fs::read(file).unwrap(), bytes);
    }
}

#[test]
fn unsupported_family_formats_leave_no_output_directory() {
    let (scratch, _) = scratch_ufo();
    let config = scratch.path().join("config.yaml");
    std::fs::write(&config, "sources: [Font.ufo]\nbuildWebfont: true\n").unwrap();
    let output = scratch.path().join("fonts");
    let (code, result) = run(&[
        "export",
        "--config",
        config.to_str().unwrap(),
        "--out",
        output.to_str().unwrap(),
    ]);
    assert_eq!(code, 3);
    let message = result["error"].as_str().unwrap();
    for capability in ["static OpenType (OTF/CFF)", "TrueType autohinting"] {
        assert!(message.contains(capability), "{message}");
    }
    assert!(!output.exists());
}

#[test]
fn spacing_scan_writes_one_review_page_without_replacing_existing_work() {
    let (dir, font) = scratch_ufo();
    let output = dir.path().join("review");
    let args = [
        "spacing-scan",
        font.to_str().unwrap(),
        "--limit",
        "2",
        "--out",
        output.to_str().unwrap(),
    ];
    let (code, result) = run(&args);
    assert_eq!(code, 0, "{result}");
    let report = std::fs::read(output.join("report.json")).unwrap();
    let page: serde_json::Value = serde_json::from_slice(&report).unwrap();
    assert!(page["rows"].as_array().unwrap().len() <= 2);
    assert!(
        page["snapshot"]
            .as_str()
            .is_some_and(|hash| !hash.is_empty())
    );
    assert!(
        std::fs::read_to_string(output.join("proof.svg"))
            .unwrap()
            .contains("<svg")
    );
    assert_ne!(run(&args).0, 0);
    assert_eq!(report, std::fs::read(output.join("report.json")).unwrap());
}

#[test]
fn project_owned_proofs_check_the_compiled_font() {
    let (dir, _) = scratch_ufo();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    for (family, source) in [
        ("arabic", "Arabic-Regular.ufo"),
        ("core", "Core.designspace"),
    ] {
        let folder = fixtures.join(family);
        let source = folder.join(source);
        let manifest = folder.join("proofs.json");
        let images = dir.path().join(family);
        let (code, report) = run(&[
            "check-proof",
            source.to_str().unwrap(),
            manifest.to_str().unwrap(),
            "--images",
            images.to_str().unwrap(),
        ]);
        assert_eq!(code, 0, "{report}");
        assert_eq!(report["ok"], true, "{report}");
        assert!(images.join("1.png").is_file());
    }

    let source = fixtures.join("core/Core.designspace");
    let manifest = dir.path().join("changed.json");
    let mut cases: serde_json::Value =
        serde_json::from_str(include_str!("../fixtures/core/proofs.json")).unwrap();
    cases[0]["expected"][0][2] = 123.into();
    std::fs::write(&manifest, cases.to_string()).unwrap();
    let check = || {
        run(&[
            "check-proof",
            source.to_str().unwrap(),
            manifest.to_str().unwrap(),
        ])
    };
    let (code, report) = check();
    assert_eq!(code, 4, "{report}");
    assert_eq!(report["cases"][0]["ok"], false);
    assert_eq!(report["cases"][1]["ok"], true);
    cases[0]["location"] = serde_json::json!({"oops": 550});
    std::fs::write(&manifest, cases.to_string()).unwrap();
    assert_eq!(check().0, 2, "a misspelled axis must not test the default");

    let mut arabic: serde_json::Value =
        serde_json::from_str(include_str!("../fixtures/arabic/proofs.json")).unwrap();
    let reference = dir.path().join("different.png");
    let image = image::RgbaImage::new(224, 192);
    image.save(&reference).unwrap();
    arabic[0]["reference_png"] = "different.png".into();
    std::fs::write(&manifest, arabic.to_string()).unwrap();
    let (code, report) = run(&[
        "check-proof",
        fixtures.join("arabic/Arabic-Regular.ufo").to_str().unwrap(),
        manifest.to_str().unwrap(),
    ]);
    assert_eq!(code, 4, "{report}");
    assert_eq!(report["cases"][0]["pixels_match"], false);
    assert_eq!(report["cases"][0]["actual"], report["cases"][0]["expected"]);
}

#[test]
fn proof_writes_svg_and_metrics() {
    let (dir, ufo) = scratch_ufo();
    let svg = dir.path().join("proof.svg");
    let (code, out) = run(&[
        "proof",
        ufo.to_str().expect("utf8"),
        "--glyphs",
        "H,O",
        "--out",
        svg.to_str().expect("utf8"),
    ]);
    assert_eq!(code, 0, "{out}");
    let text = std::fs::read_to_string(&svg).expect("svg written");
    assert!(text.starts_with("<svg"));
    assert_eq!(text.matches("<path ").count(), 2);
    let glyphs = out["glyphs"].as_array().expect("metrics");
    assert_eq!(glyphs[0]["glyph"], "H");
    assert!(glyphs[0]["advance"].as_f64().expect("advance") > 0.0);
    assert!(glyphs[0]["lsb"].is_number());
}

#[test]
fn proposals_list_install_and_discard_through_the_binary() {
    let (_dir, ufo) = scratch_ufo();
    let path = ufo.to_str().expect("utf8");

    // A tool wrote a proposal: H moved right, O with a contour gone.
    let mut font = norad::Font::load(&ufo).expect("loads");
    let mut h = font.get_glyph("H").expect("H").clone();
    let h_revision = runebender::formats::ufo::glyph_revision(&h).expect("H revision");
    let width_before = h.width;
    for c in &mut h.contours {
        for p in &mut c.points {
            p.x += 20.0;
        }
    }
    h.width += 40.0;
    let mut o = font.get_glyph("O").expect("O").clone();
    let o_revision = runebender::formats::ufo::glyph_revision(&o).expect("O revision");
    o.contours.pop();
    runebender::formats::metadata::lib_keys::write_proposal_base(
        &mut h,
        &h_revision,
        "binary test",
    );
    runebender::formats::metadata::lib_keys::write_proposal_base(
        &mut o,
        &o_revision,
        "binary test",
    );
    runebender::formats::proposal_ufo::write_proposal_layer(&mut font, "bolden", [h, o])
        .expect("written");
    font.save(&ufo).expect("saved");

    let (code, out) = run(&["proposal", "list", path]);
    assert_eq!(code, 0);
    let list = out["proposals"].as_array().expect("list");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["task"], "bolden");
    assert_eq!(list[0]["compatible"], serde_json::json!(["H"]));
    assert_eq!(list[0]["incompatible"].as_array().expect("pairs").len(), 1);

    let (code, out) = run(&["proposal", "install", path, "--task", "bolden"]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(out["installed"]["installed"], serde_json::json!(["H"]));
    assert_eq!(
        out["installed"]["skipped"].as_array().expect("skips").len(),
        1
    );
    assert_eq!(out["installed"]["layer_removed"], false);

    let font = norad::Font::load(&ufo).expect("reloads");
    assert_eq!(font.get_glyph("H").expect("H").width, width_before + 40.0);
    assert_eq!(font.get_glyph("O").expect("O").contours.len(), 2);

    let (code, out) = run(&["proposal", "discard", path, "--task", "bolden"]);
    assert_eq!(code, 0);
    assert_eq!(out["discarded"], 1);
    let (code, out) = run(&["proposal", "discard", path, "--task", "bolden"]);
    assert_eq!(code, 2);
    assert_eq!(out["error"]["kind"], "no_proposal");
}

#[test]
fn propose_without_font_ml_says_so_with_code_3() {
    let (_dir, ufo) = scratch_ufo();
    let output = Command::new(env!("CARGO_BIN_EXE_runebender"))
        .args(["--json", "propose", "bolden", ufo.to_str().expect("utf8")])
        .env("RUNEBENDER_FONT_ML", "")
        .env("PATH", "/nonexistent")
        .output()
        .expect("runs");
    assert_eq!(output.status.code(), Some(3));
    let out: serde_json::Value = serde_json::from_slice(&output.stdout).expect("json on stdout");
    assert_eq!(out["ok"], false);
}

#[test]
fn propose_runs_the_tool_and_reports_what_it_left() {
    let (dir, ufo) = scratch_ufo();
    // A stand-in font-ml: prints JSON and writes a proposal layer by
    // hand, the way the real one will.
    let tool = dir.path().join("font-ml");
    std::fs::write(
        &tool,
        "#!/bin/sh\n\
         case \"$1\" in tasks) echo '{\"tasks\":[{\"name\":\"bolden\",\"implemented\":true},{\"name\":\"kerning\",\"implemented\":false}]}'; exit 0;; esac\n\
         case \"$*\" in *--write*) ;; *) echo '{\"error\":\"no --write\"}'; exit 4;; esac\n\
         echo '{\"ok\":true,\"glyph\":\"H\"}'\n\
         exit 0\n",
    )
    .expect("script");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    let mut font = norad::Font::load(&ufo).expect("loads");
    let h = font.get_glyph("H").expect("H").clone();
    runebender::formats::proposal_ufo::write_proposal_layer(&mut font, "bolden", [h])
        .expect("written");
    font.save(&ufo).expect("saved");

    let (code, out) = run(&[
        "propose",
        "bolden",
        ufo.to_str().expect("utf8"),
        "--tool",
        tool.to_str().expect("utf8"),
        "--glyphs",
        "H",
    ]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(out["ok"], true);
    assert_eq!(out["report"]["glyph"], "H");
    assert_eq!(out["proposal"]["task"], "bolden");
    assert_eq!(out["proposal"]["glyphs"], serde_json::json!(["H"]));

    // A task the tool names but has not built is code 3; one it does
    // not name is a usage error that lists what it knows.
    let tool_arg = tool.to_str().expect("utf8");
    let (code, out) = run(&[
        "propose",
        "kerning",
        ufo.to_str().expect("utf8"),
        "--tool",
        tool_arg,
    ]);
    assert_eq!(code, 3, "{out}");
    let (code, out) = run(&[
        "propose",
        "hint",
        ufo.to_str().expect("utf8"),
        "--tool",
        tool_arg,
    ]);
    assert_eq!(code, 2, "{out}");
    assert!(out["error"].as_str().expect("message").contains("bolden"));
}

/// The demo workflow: font and model into bolden, then compare and
/// install. Written here rather than read from runebender-demo, so
/// the test needs nothing beside this checkout.
fn demo_graph(dir: &Path) -> PathBuf {
    let file = dir.join("bolden.graph.json");
    std::fs::write(
        &file,
        r#"{
  "version": 1,
  "nodes": [
    { "id": 1, "type": "core.source" },
    { "id": 2, "type": "core.model", "values": { "name": "virtua-12m-bolden" } },
    { "id": 3, "type": "font-ml.bolden" },
    { "id": 4, "type": "core.master", "values": { "name": "Bold" } },
    { "id": 5, "type": "core.compare" },
    { "id": 6, "type": "core.install" }
  ],
  "links": [
    [1, "source", 3, "source"],
    [1, "glyphs", 3, "glyphs"],
    [2, "model", 3, "model"],
    [3, "layer", 5, "layer"],
    [4, "source", 5, "against"],
    [3, "layer", 6, "layer"]
  ]
}"#,
    )
    .expect("write");
    file
}

/// A stand-in font-ml that declares bolden and nothing else.
fn stand_in_font_ml(dir: &Path) -> PathBuf {
    let tool = dir.join("font-ml");
    std::fs::write(
        &tool,
        r#"#!/bin/sh
if [ "$1" = "tasks" ]; then
  echo '{"tasks":[{"name":"bolden","title":"Bolden","help":"","implemented":true,"inputs":[{"name":"source","kind":"source","required":true,"help":""},{"name":"model","kind":"model","required":true,"help":""},{"name":"glyph","kind":"glyphs","required":false,"help":""},{"name":"strength","kind":"number","required":false,"default":1.0,"help":""},{"name":"write","kind":"flag","required":false,"help":""}],"outputs":[{"name":"com.runebender.proposal.bolden","kind":"layer","help":""},{"name":"glyphs","kind":"rows","help":""}]}]}'
  exit 0
fi
exit 4
"#,
    )
    .expect("write");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    tool
}

#[test]
fn graph_check_accepts_the_demo_with_the_tool_present() {
    let (dir, _ufo) = scratch_ufo();
    let file = demo_graph(dir.path());
    let tool = stand_in_font_ml(dir.path());
    let (code, out) = run(&[
        "graph",
        "check",
        file.to_str().expect("utf8"),
        "--tool",
        tool.to_str().expect("utf8"),
    ]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(out["ok"], true);
    assert_eq!(out["nodes"], 6);
    assert_eq!(out["problems"].as_array().expect("list").len(), 0);
    let order = out["order"].as_array().expect("order");
    let at = |id: u64| {
        order
            .iter()
            .position(|v| v.as_u64() == Some(id))
            .expect("in order")
    };
    assert!(at(3) > at(1) && at(3) > at(2) && at(5) > at(3) && at(6) > at(3));
}

#[test]
fn graph_check_names_a_missing_tool_and_a_bad_link() {
    let (dir, _ufo) = scratch_ufo();
    let file = demo_graph(dir.path());
    let mut text = std::fs::read_to_string(&file).expect("read");
    text = text.replace(
        r#"[1, "glyphs", 3, "glyphs"]"#,
        r#"[1, "glyphs", 3, "model"]"#,
    );
    std::fs::write(&file, text).expect("write");
    // A tool path that does not exist: font-ml.bolden is then unknown.
    let (code, out) = run(&[
        "graph",
        "check",
        file.to_str().expect("utf8"),
        "--tool",
        "/nowhere/font-ml",
    ]);
    assert_eq!(code, 2);
    assert_eq!(out["ok"], false);
    let problems = out["problems"].as_array().expect("list");
    assert!(problems.iter().any(|p| p["problem"] == "unknown_type"));
    assert!(problems.iter().any(|p| p["problem"] == "double_input"));
}

#[test]
fn graph_schema_and_types_print() {
    let (code, out) = run(&["graph", "schema"]);
    assert_eq!(code, 0);
    assert!(out["properties"]["links"].is_object());
    let (code, out) = run(&["graph", "types", "--tool", "/nowhere/font-ml"]);
    assert_eq!(code, 0);
    let names: Vec<&str> = out["types"]
        .as_array()
        .expect("list")
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(names.contains(&"core.source") && names.contains(&"core.install"));
    assert!(out["tool"].is_null());
}

#[test]
fn graph_run_runs_core_nodes_and_skips_them_the_second_time() {
    let (dir, ufo) = scratch_ufo();
    let file = dir.path().join("proof.graph.json");
    let svg = dir.path().join("sheet.svg");
    std::fs::write(
        &file,
        format!(
            r#"{{
  "version": 1,
  "nodes": [
    {{ "id": 1, "type": "core.source" }},
    {{ "id": 2, "type": "core.proof", "values": {{ "out": "{}" }} }},
    {{ "id": 3, "type": "core.note", "values": {{ "text": "H and O only" }} }}
  ],
  "links": [[1, "source", 2, "source"]]
}}"#,
            svg.display()
        ),
    )
    .expect("write");
    let args = [
        "graph",
        "run",
        file.to_str().expect("utf8"),
        "--font",
        ufo.to_str().expect("utf8"),
        "--glyphs",
        "H,O",
        "--tool",
        "/nowhere/font-ml",
    ];
    let (code, out) = run(&args);
    assert_eq!(code, 0, "{out}");
    assert_eq!(out["ok"], true);
    let nodes = out["nodes"].as_array().expect("nodes");
    assert_eq!(nodes.len(), 3);
    assert!(nodes.iter().all(|n| n["status"] == "ran"), "{out}");
    let typed: runebender::automation::agent_graph::results::DiskGraphRunResult =
        serde_json::from_value(out.clone()).unwrap();
    assert_eq!(typed.file, file);
    assert_eq!(typed.font, ufo);
    assert_eq!(typed.nodes.len(), 3);
    assert!(svg.is_file());
    let text = std::fs::read_to_string(&svg).expect("svg");
    assert!(
        text.matches("<path ").count() > 2,
        "every drawn glyph, not the selection"
    );

    // Nothing changed: the proof is skipped. The cache sits beside
    // the file.
    assert!(dir.path().join(".proof.graph.json.cache").is_file());
    let (code, out) = run(&args);
    assert_eq!(code, 0, "{out}");
    let nodes = out["nodes"].as_array().expect("nodes");
    let proof = nodes.iter().find(|n| n["id"] == 2).expect("proof node");
    assert_eq!(proof["status"], "skipped", "{out}");

    let agent_run = call_agent(&ufo, "graph_run", serde_json::json!({"file":file}));
    assert_eq!(agent_run["ok"], true, "{agent_run}");
    let agent_run: runebender::automation::agent_graph::results::DiskGraphRunResult =
        serde_json::from_value(agent_run["result"].clone()).unwrap();
    assert_eq!(agent_run.file, file);
    assert_eq!(agent_run.font, ufo);

    // Font metrics affect the SVG even when no glif changes.
    let fontinfo = ufo.join("fontinfo.plist");
    let info = std::fs::read_to_string(&fontinfo).expect("font info");
    let changed = info.replacen(
        "<key>unitsPerEm</key>\n\t<integer>1024</integer>",
        "<key>unitsPerEm</key>\n\t<integer>1100</integer>",
        1,
    );
    assert_ne!(info, changed, "fixture has a unitsPerEm value to edit");
    std::fs::write(&fontinfo, changed).expect("write font info");
    let (code, out) = run(&args);
    assert_eq!(code, 0, "{out}");
    let nodes = out["nodes"].as_array().expect("nodes");
    let proof = nodes.iter().find(|n| n["id"] == 2).expect("proof node");
    assert_eq!(proof["status"], "ran", "{out}");
    let changed_svg = std::fs::read_to_string(&svg).expect("updated svg");
    assert_ne!(text, changed_svg, "proof uses the changed unitsPerEm");

    let (code, out) = run(&args);
    assert_eq!(code, 0, "{out}");
    let nodes = out["nodes"].as_array().expect("nodes");
    let proof = nodes.iter().find(|n| n["id"] == 2).expect("proof node");
    assert_eq!(proof["status"], "skipped", "{out}");

    // Edit a glyph in the font: the proof runs again.
    let glif = glif_path(&ufo, "H");
    let mut text = std::fs::read_to_string(&glif).expect("glif");
    text = text.replacen("<point x=\"", "<point x=\"1", 1);
    std::fs::write(&glif, text).expect("write glif");
    let (code, out) = run(&args);
    assert_eq!(code, 0, "{out}");
    let nodes = out["nodes"].as_array().expect("nodes");
    let proof = nodes.iter().find(|n| n["id"] == 2).expect("proof node");
    assert_eq!(proof["status"], "ran", "{out}");

    // An artifact edited at the same path must not masquerade as a cached proof.
    std::fs::write(&svg, "replaced artifact").expect("replace proof");
    let (code, out) = run(&args);
    assert_eq!(code, 0, "{out}");
    let proof = out["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["id"] == 2)
        .unwrap();
    assert_eq!(proof["status"], "ran", "{out}");
    assert!(std::fs::read_to_string(&svg).unwrap().contains("<svg"));

    // A missing output must be recreated from unchanged inputs.
    std::fs::remove_file(&svg).expect("remove proof");
    let (code, out) = run(&args);
    assert_eq!(code, 0, "{out}");
    let nodes = out["nodes"].as_array().expect("nodes");
    let proof = nodes.iter().find(|n| n["id"] == 2).expect("proof node");
    assert_eq!(proof["status"], "ran", "{out}");
    assert!(svg.is_file());
}

#[cfg(unix)]
#[test]
fn graph_run_invalidates_cache_when_worker_is_replaced_at_the_same_path() {
    use std::os::unix::fs::PermissionsExt as _;

    let (dir, ufo) = scratch_ufo();
    let graph = dir.path().join("worker.graph.json");
    let worker = dir.path().join("font-ml");
    std::fs::write(
        &graph,
        r#"{"version":1,"nodes":[{"id":1,"type":"font-ml.report"}],"links":[]}"#,
    )
    .unwrap();
    let replace_worker = |version: u32| {
        let tasks = serde_json::json!({"tasks":[{
            "name":"report", "implemented":true, "inputs":[], "outputs":[],
            "execution":{"schema_version":1,"cache":"input_fingerprint"}
        }]});
        let report = serde_json::json!({"ok":true,"version":version});
        std::fs::write(
            &worker,
            format!(
                "#!/bin/sh\ncase \"$1\" in\n tasks) printf '%s\\n' '{tasks}' ;;\n run) printf '%s\\n' '{report}' ;;\n *) exit 1 ;;\nesac\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(&worker, std::fs::Permissions::from_mode(0o700)).unwrap();
    };
    let args = [
        "graph",
        "run",
        graph.to_str().unwrap(),
        "--font",
        ufo.to_str().unwrap(),
        "--tool",
        worker.to_str().unwrap(),
    ];
    replace_worker(1);
    for (status, version) in [("ran", 1), ("skipped", 1), ("ran", 2), ("skipped", 2)] {
        if status == "ran" && version == 2 {
            replace_worker(2);
        }
        let (code, result) = run(&args);
        assert_eq!(code, 0, "{result}");
        assert_eq!(result["nodes"][0]["status"], status, "{result}");
        assert_eq!(result["nodes"][0]["report"]["version"], version, "{result}");
    }
}

#[cfg(unix)]
#[test]
fn graph_rows_cross_real_worker_arguments_without_loss_and_obey_cache_policy() {
    use serde_json::json;
    use std::os::unix::fs::PermissionsExt as _;

    let (dir, ufo) = scratch_ufo();
    let worker = dir.path().join("font-ml");
    let manifest = dir.path().join("tasks.json");
    let calls = dir.path().join("calls.txt");
    let graph_path = dir.path().join("rows.graph.json");
    std::fs::write(&worker, r#"#!/usr/bin/env python3
import json, pathlib, sys
root = pathlib.Path(__file__).parent
if sys.argv[1] == 'tasks':
    print((root / 'tasks.json').read_text())
    sys.exit(0)
task = sys.argv[2]
with (root / 'calls.txt').open('a') as log:
    log.write(task + '\n')
def arg(name):
    return sys.argv[sys.argv.index(name) + 1]
if task == 'emit':
    print(json.dumps({'rows': json.loads(arg('--payload'))}, ensure_ascii=False))
elif task == 'consume':
    first = json.loads(arg('--first-rows'))
    second = json.loads(arg('--second-rows'))
    print(json.dumps({'rows': first + second, 'received': {'first': first, 'second': second}}, ensure_ascii=False))
else:
    raise RuntimeError('unexpected task')
"#).unwrap();
    std::fs::set_permissions(&worker, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut tasks = json!({"tasks":[
        {"name":"emit","implemented":true,"inputs":[{"name":"payload","kind":"text","required":true}],"outputs":[{"name":"rows","kind":"rows"}],"execution":{"schema_version":1,"cache":"input_fingerprint"}},
        {"name":"consume","implemented":true,"inputs":[{"name":"first_rows","kind":"rows","required":true},{"name":"second_rows","kind":"rows","required":true}],"outputs":[{"name":"rows","kind":"rows"}],"execution":{"schema_version":1,"cache":"input_fingerprint","rows_input":"json_argument","effects":"pure"}}
    ]});
    std::fs::write(&manifest, serde_json::to_vec(&tasks).unwrap()).unwrap();
    let rows = json!([{"glyph":"alef.א","score":0.25,"nested":{"flags":[true,false,null],"text":"quote \" slash \\ newline\n --flag $(literal)"}},[1,"é",null],42]);
    let mut graph = json!({"version":1,"nodes":[
        {"id":1,"type":"font-ml.emit","values":{"payload":rows.to_string()}},
        {"id":2,"type":"font-ml.consume"},
        {"id":3,"type":"font-ml.emit","values":{"payload":"[]"}}
    ],"links":[[1,"rows",2,"first_rows"],[3,"rows",2,"second_rows"]]});
    std::fs::write(&graph_path, serde_json::to_vec(&graph).unwrap()).unwrap();
    let args = [
        "graph",
        "run",
        graph_path.to_str().unwrap(),
        "--font",
        ufo.to_str().unwrap(),
        "--tool",
        worker.to_str().unwrap(),
    ];
    let (code, types) = run(&["graph", "types", "--tool", worker.to_str().unwrap()]);
    assert_eq!(code, 0, "{types}");
    let consumer = types["types"]
        .as_array()
        .unwrap()
        .iter()
        .find(|node| node["name"] == "font-ml.consume")
        .unwrap();
    assert_eq!(consumer["execution"]["effects"], "trusted_process");
    assert_eq!(consumer["execution"]["rows_input"], "json_argument");
    for expected in ["ran", "skipped"] {
        let (code, report) = run(&args);
        assert_eq!(code, 0, "{report}");
        let result = report["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|node| node["id"] == 2)
            .unwrap();
        assert_eq!(result["status"], expected, "{report}");
        assert_eq!(
            result["report"]["received"],
            json!({"first":rows,"second":[]})
        );
    }
    assert_eq!(std::fs::read_to_string(&calls).unwrap().lines().count(), 3);
    let changed = json!([{"glyph":"alef.א","score":0.75}]);
    graph["nodes"][0]["values"]["payload"] = json!(changed.to_string());
    std::fs::write(&graph_path, serde_json::to_vec(&graph).unwrap()).unwrap();
    let (code, report) = run(&args);
    assert_eq!(code, 0, "{report}");
    let result = report["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|node| node["id"] == 2)
        .unwrap();
    assert_eq!(result["status"], "ran", "{report}");
    assert_eq!(result["report"]["received"]["first"], changed);
    assert_eq!(std::fs::read_to_string(&calls).unwrap().lines().count(), 5);

    // Discovery policy changes invalidate cache without changing executable bytes.
    tasks["tasks"][1]["execution"]["cache"] = json!("never");
    std::fs::write(&manifest, serde_json::to_vec(&tasks).unwrap()).unwrap();
    for _ in 0..2 {
        let (code, report) = run(&args);
        assert_eq!(code, 0, "{report}");
        let result = report["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|node| node["id"] == 2)
            .unwrap();
        assert_eq!(result["status"], "ran", "{report}");
    }
    let before = std::fs::read_to_string(&calls).unwrap();
    assert_eq!(before.lines().count(), 7);
    tasks["tasks"][1]["execution"]["rows_input"] = json!("unsupported");
    std::fs::write(&manifest, serde_json::to_vec(&tasks).unwrap()).unwrap();
    let (code, report) = run(&args);
    assert_ne!(code, 0, "{report}");
    let result = report["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|node| node["id"] == 2)
        .unwrap();
    assert_eq!(result["status"], "failed", "{report}");
    assert!(
        result["report"]["error"].as_str().unwrap().contains("Rows"),
        "{report}"
    );
    assert_eq!(std::fs::read_to_string(&calls).unwrap(), before);
}

/// Drives the MCP server over its stdio: one JSON-RPC message per
/// line in, one per line out.
fn mcp_session(
    font: &Path,
    tool: &Path,
    requests: &[serde_json::Value],
    extra: &[&str],
) -> Vec<serde_json::Value> {
    use std::io::{BufRead as _, BufReader, Write as _};
    let mut child = Command::new(env!("CARGO_BIN_EXE_runebender"))
        .arg("mcp")
        .arg("--font")
        .arg(font)
        .arg("--tool")
        .arg(tool)
        .args(extra)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("the server starts");
    let mut stdin = child.stdin.take().expect("stdin");
    let stdout = child.stdout.take().expect("stdout");
    let mut lines = BufReader::new(stdout).lines();
    let mut replies = Vec::new();
    for request in requests {
        writeln!(stdin, "{request}").expect("write");
        stdin.flush().expect("flush");
        // A notification (no id) gets no reply.
        if request.get("id").is_some() {
            let line = lines.next().expect("a reply").expect("a line");
            replies.push(serde_json::from_str(&line).expect("json"));
        }
    }
    drop(stdin);
    let _ = child.wait();
    replies
}

#[test]
fn mcp_core_lists_and_dispatches_only_curated_tools() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/core/Core-Regular.ufo");
    let requests = [
        serde_json::json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
        serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"graph_run"}}),
    ];
    let core = mcp_session(
        &source,
        Path::new("unused"),
        &requests,
        &["--toolset", "core"],
    );
    let full = mcp_session(
        &source,
        Path::new("unused"),
        &requests[..1],
        &["--toolset", "full"],
    );
    let includes = |tool_list: &serde_json::Value, name: &str| {
        tool_list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool["name"] == name)
    };
    assert!(includes(&core[0], "google_fonts_qa"));
    assert!(!includes(&core[0], "graph_run"));
    assert!(includes(&full[0], "graph_run"));
    assert_eq!(core[1]["result"]["isError"], true);
    assert!(core[1].to_string().contains("selected toolset"));
}

#[test]
fn mcp_lists_the_agent_tools_and_calls_them() {
    let (dir, ufo) = scratch_ufo();
    let tool = stand_in_font_ml(dir.path());
    let replies = mcp_session(
        &ufo,
        &tool,
        &[
            serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": { "protocolVersion": "2024-11-05", "capabilities": {},
                            "clientInfo": { "name": "test", "version": "0" } } }),
            serde_json::json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
            serde_json::json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
            serde_json::json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call",
                "params": { "name": "font_info", "arguments": {} } }),
            serde_json::json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/call",
                "params": { "name": "propose",
                            "arguments": { "task": "bolden", "model": "/nowhere", "glyphs": ["H"] } } }),
            serde_json::json!({ "jsonrpc": "2.0", "id": 5, "method": "nothing/here" }),
        ],
        &[],
    );
    assert_eq!(replies.len(), 5);
    let init = &replies[0]["result"];
    assert_eq!(init["protocolVersion"], "2024-11-05");
    assert_eq!(init["serverInfo"]["name"], "runebender");
    assert!(
        init["instructions"]
            .as_str()
            .expect("text")
            .contains("No tool edits the font")
    );

    let tools = replies[1]["result"]["tools"].as_array().expect("tools");
    let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    assert!(names.contains(&"font_info") && names.contains(&"propose"));
    assert!(
        !names.iter().any(|n| n.contains("install")),
        "install is not a tool"
    );
    assert!(tools[0]["inputSchema"]["type"] == "object");

    // font_info: the result is the info JSON as text.
    let info = &replies[2]["result"];
    assert_eq!(info["isError"], false);
    let text = info["content"][0]["text"].as_str().expect("text");
    let parsed: serde_json::Value = serde_json::from_str(text).expect("json in text");
    assert_eq!(parsed["family"], FAMILY);

    // propose through the stand-in, which exits 4: reported, not crashed.
    let propose = &replies[3]["result"];
    assert_eq!(propose["isError"], true, "{propose}");

    // An unknown method is a JSON-RPC error, not a dropped line.
    assert_eq!(replies[4]["error"]["code"], -32601);
}

#[test]
fn mcp_protocol_versions_keep_disk_results_in_step_with_the_cli() {
    use serde_json::{Value, json};

    let (dir, ufo) = scratch_ufo();
    let tool = stand_in_font_ml(dir.path());
    let font_info = call_agent(&ufo, "font_info", json!({}));
    let missing_glyph = call_agent(&ufo, "read_glyph", json!({}));
    assert_eq!(font_info["ok"], true);
    assert_eq!(missing_glyph["ok"], false);
    let (default_code, default_tools) = run(&["agent", "tools"]);
    let (contract_code, contract_tools) = run(&["agent", "tools", "--contracts"]);
    assert_eq!((default_code, contract_code), (0, 0));
    assert!(default_tools.get("contracts").is_none());
    assert_eq!(default_tools["tools"], contract_tools["tools"]);
    let contracts = contract_tools["contracts"].as_array().unwrap();
    assert_eq!(
        contracts.len(),
        default_tools["tools"].as_array().unwrap().len()
    );
    for (contract, tool) in contracts
        .iter()
        .zip(default_tools["tools"].as_array().unwrap())
    {
        assert_eq!(contract["contract_version"], 1);
        assert_eq!(contract["surface"], "disk");
        assert_eq!(contract["tool"], *tool);
    }
    let proof_contract = contracts
        .iter()
        .find(|item| item["tool"]["name"] == "proof")
        .unwrap();
    assert_eq!(proof_contract["effects"]["writes_files"], true);
    let propose_contract = contracts
        .iter()
        .find(|item| item["tool"]["name"] == "propose")
        .unwrap();
    assert_eq!(propose_contract["effects"]["runs_local_code"], true);

    for (requested, negotiated) in [
        ("2024-11-05", "2024-11-05"),
        ("2025-03-26", "2025-03-26"),
        ("2025-06-18", "2025-06-18"),
        ("2025-11-25", "2025-11-25"),
        ("2099-01-01", "2025-11-25"),
    ] {
        let replies = mcp_session(
            &ufo,
            &tool,
            &[
                json!({"jsonrpc":"2.0","id":1,"method":"initialize",
                    "params":{"protocolVersion":requested,"capabilities":{},
                        "clientInfo":{"name":"test","version":"1"}}}),
                json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
                json!({"jsonrpc":"2.0","id":3,"method":"tools/call",
                    "params":{"name":"font_info","arguments":{}}}),
                json!({"jsonrpc":"2.0","id":4,"method":"tools/call",
                    "params":{"name":"read_glyph","arguments":{}}}),
            ],
            &[],
        );
        assert_eq!(replies[0]["result"]["protocolVersion"], negotiated);
        let tools = replies[1]["result"]["tools"].as_array().unwrap();
        let info_tool = tools
            .iter()
            .find(|tool| tool["name"] == "font_info")
            .unwrap();
        let propose_tool = tools.iter().find(|tool| tool["name"] == "propose").unwrap();
        assert_eq!(info_tool["inputSchema"]["type"], "object");
        assert_eq!(propose_tool["inputSchema"]["type"], "object");
        for descriptor in tools {
            assert_eq!(
                descriptor.get("annotations").is_some(),
                negotiated != "2024-11-05"
            );
            if negotiated < "2025-06-18" {
                assert!(descriptor.get("outputSchema").is_none());
            } else if let Some(schema) = descriptor.get("outputSchema") {
                assert_eq!(schema["type"], "object");
                assert!(
                    schema[if descriptor["name"] == "graph_run" {
                        "anyOf"
                    } else {
                        "oneOf"
                    }]
                    .as_array()
                    .is_some_and(|cases| cases.len() == 2)
                );
            }
        }
        if negotiated != "2024-11-05" {
            assert_eq!(info_tool["annotations"]["readOnlyHint"], true);
            assert_eq!(propose_tool["annotations"]["readOnlyHint"], false);
        }
        if requested == "2025-11-25" {
            for (descriptor, contract) in tools.iter().zip(contracts) {
                assert_eq!(descriptor["name"], contract["tool"]["name"]);
                assert_eq!(descriptor["description"], contract["tool"]["description"]);
                assert_eq!(
                    descriptor["inputSchema"],
                    runebender::automation::tool_contracts::published_schema(
                        &contract["tool"]["parameters"]
                    )
                );
                let effects = &contract["effects"];
                let read_only = [
                    "mutates_document",
                    "mutates_session",
                    "writes_files",
                    "runs_local_code",
                ]
                .iter()
                .all(|field| effects[*field] == false);
                assert_eq!(descriptor["annotations"]["readOnlyHint"], read_only);
                assert_eq!(
                    descriptor["annotations"]["destructiveHint"],
                    effects["destructive"]
                );
                assert_eq!(
                    descriptor["annotations"]["idempotentHint"],
                    effects["idempotent"]
                );
                assert_eq!(
                    descriptor["annotations"]["openWorldHint"],
                    effects["open_world"]
                );
                if contract["output_schema"].is_null() {
                    assert!(descriptor.get("outputSchema").is_none());
                } else {
                    assert_eq!(
                        descriptor["outputSchema"],
                        runebender::automation::tool_contracts::published_schema(
                            &contract["output_schema"]
                        )
                    );
                }
            }
            let project = tools
                .iter()
                .find(|tool| tool["name"] == "project_info")
                .unwrap();
            let cases = project["outputSchema"]["oneOf"].as_array().unwrap();
            assert_eq!(cases.len(), 2);
            assert_eq!(cases[0]["properties"]["masters"]["type"], "array");
            assert!(
                cases[0]["required"]
                    .as_array()
                    .unwrap()
                    .contains(&json!("masters"))
            );
            assert!(
                cases[1]["required"]
                    .as_array()
                    .unwrap()
                    .contains(&json!("error"))
            );
        }
        for (reply, cli) in [(&replies[2], &font_info), (&replies[3], &missing_glyph)] {
            let result = &reply["result"];
            assert_eq!(result["isError"], !cli["ok"].as_bool().unwrap());
            let text = result["content"][0]["text"].as_str().unwrap();
            let parsed: Value = serde_json::from_str(text).unwrap();
            assert_eq!(parsed, cli["result"]);
            if negotiated >= "2025-06-18" {
                assert_eq!(result["structuredContent"], parsed);
            } else {
                assert!(result.get("structuredContent").is_none());
            }
        }
    }

    // Older clients in this repository send tools/list before initialize.
    let replies = mcp_session(
        &ufo,
        &tool,
        &[json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
            "params":{"name":"font_info","arguments":{}}})],
        &[],
    );
    assert_eq!(
        replies[0]["result"]["structuredContent"],
        font_info["result"]
    );
}

#[cfg(feature = "integration-fonts")]
#[test]
fn compose_derives_marks_and_the_result_shapes() {
    use runebender::text::shape::{ShapingFont, ShapingGlyph, ShapingSource};
    let (_dir, ufo) = scratch_virtua();
    let path = ufo.to_str().expect("utf8");
    // Make the representative targets stale in our owned copy. The upstream fixture
    // gains finished composites over time, so the font-wide pending count is not a contract.
    let mut fixture = norad::Font::load(&ufo).expect("loads the owned fixture");
    for name in ["Aacute", "alefHamzaabove-ar", "alefHamzaabove-ar.fina"] {
        let glyph = fixture.get_glyph_mut(name).expect("fixture has the target");
        glyph.contours.clear();
        glyph.components.clear();
    }
    fixture.save(&ufo).expect("save only the owned fixture");
    // Report first: a Latin accent and an Arabic hamza both derive
    // from their decompositions; a positional form from its stem.
    let (code, out) = run(&[
        "compose",
        path,
        "--glyphs",
        "Aacute,alefHamzaabove-ar,alefHamzaabove-ar.fina",
    ]);
    assert_eq!(code, 0, "{out}");
    let derived = out["derived"].as_array().expect("derived");
    assert_eq!(derived.len(), 3, "{out}");
    let by_name = |n: &str| derived.iter().find(|d| d["glyph"] == n).expect(n).clone();
    assert_eq!(by_name("Aacute")["recipe"]["base"], "A");
    assert_eq!(by_name("alefHamzaabove-ar")["recipe"]["source"], "unicode");
    assert_eq!(
        by_name("alefHamzaabove-ar.fina")["recipe"]["source"],
        "name"
    );
    assert_eq!(
        by_name("alefHamzaabove-ar.fina")["recipe"]["base"],
        "alef-ar.fina"
    );
    assert!(out["proposal"].is_null(), "no --write, no layer");

    // Write the whole font's recipes and install them.
    let (code, out) = run(&["compose", path, "--write"]);
    assert_eq!(code, 0, "{out}");
    let proposed = out["proposed"].as_array().expect("proposed");
    for name in ["Aacute", "alefHamzaabove-ar", "alefHamzaabove-ar.fina"] {
        assert!(
            proposed.iter().any(|glyph| glyph == name),
            "missing {name}: {out}"
        );
    }
    let (code, out) = run(&["proposal", "list", path]);
    assert_eq!(code, 0);
    assert!(out.to_string().contains("\"compose\""), "{out}");
    let (code, out) = run(&[
        "proposal",
        "install",
        path,
        "--task",
        "compose",
        "--any-structure",
    ]);
    assert_eq!(code, 0, "{out}");

    // The installed composites shape: U+0623 is the derived glyph, and
    // in a word its final form, which was derived by name.
    let font = norad::Font::load(&ufo).expect("loads");
    let features = std::fs::read_to_string(ufo.join("features.fea")).expect("fea");
    let order: Vec<String> = std::iter::once(".notdef".to_string())
        .chain(
            font.default_layer()
                .iter()
                .map(|g| g.name().to_string())
                .filter(|n| n != ".notdef"),
        )
        .collect();
    let glyphs = order
        .iter()
        .map(|name| {
            let g = font.get_glyph(name.as_str());
            ShapingGlyph {
                name: name.clone(),
                advance: g.map_or(0.0, |g| g.width),
                height: g.map_or(0.0, |g| g.height),
                unicodes: g
                    .map(|g| g.codepoints.iter().map(|c| c as u32).collect())
                    .unwrap_or_default(),
            }
        })
        .collect();
    let shaper = ShapingFont::build(&ShapingSource {
        units_per_em: 1024.0,
        glyphs,
        features,
    })
    .expect("shaping font builds");
    let names = |text: &str| -> Vec<String> {
        shaper
            .shape(text, true)
            .expect("shapes")
            .iter()
            .map(|g| shaper.glyph_name(g.glyph_id).unwrap_or("?").to_string())
            .collect()
    };
    assert_eq!(names("\u{0623}"), ["alefHamzaabove-ar"]);
    let word = names("\u{0628}\u{0623}");
    assert!(
        word.contains(&"alefHamzaabove-ar.fina".to_string()),
        "{word:?}"
    );
    let installed = font.get_glyph("alefHamzaabove-ar.fina").expect("installed");
    assert_eq!(installed.components[0].base.as_str(), "alef-ar.fina");
}

fn call_agent(font: &Path, name: &str, args: serde_json::Value) -> serde_json::Value {
    run(&[
        "agent",
        "call",
        name,
        "--font",
        font.to_str().unwrap(),
        "--args",
        &args.to_string(),
    ])
    .1
}

#[test]
fn exact_edits_round_trip_without_rewriting_foreground() {
    let (dir, ufo) = scratch_ufo();
    let font = norad::Font::load(&ufo).unwrap();
    let glif = ufo
        .join(font.default_layer().path())
        .join(font.default_layer().get_path("n").unwrap());
    let before = std::fs::read(&glif).unwrap();
    let read = call_agent(&ufo, "read_glyph", serde_json::json!({"glyph": "n"}));
    assert_eq!(read["ok"], true, "{read}");
    let width = read["result"]["advance"].as_f64().unwrap();
    let batch = serde_json::json!({"task": "spacing-test", "reason": "Compare a wider right sidebearing",
        "edits": [{"glyph": "n", "expected_revision": read["result"]["revision"],
        "operations": [{"op": "set_width", "width": width + 12.0}]}]});
    let result = call_agent(&ufo, "propose_edits", batch.clone());
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(std::fs::read(&glif).unwrap(), before);
    let reloaded = norad::Font::load(&ufo).unwrap();
    assert_eq!(reloaded.get_glyph("n").unwrap().width, width);
    assert_eq!(
        reloaded
            .layers
            .get("com.runebender.proposal.spacing-test")
            .unwrap()
            .get_glyph("n")
            .unwrap()
            .width,
        width + 12.0
    );
    assert_eq!(call_agent(&ufo, "propose_edits", batch)["ok"], false);
    let proof = call_agent(
        &ufo,
        "proof",
        serde_json::json!({"glyphs": ["n"], "layer": "com.runebender.proposal.spacing-test"}),
    );
    assert_eq!(proof["ok"], true, "{proof}");
    assert_eq!(proof["result"]["glyphs"][0]["advance"], width + 12.0);
    assert!(
        proof["result"]["svg_content"]
            .as_str()
            .unwrap()
            .contains("<text")
    );
    let _ = std::fs::remove_file(proof["result"]["svg"].as_str().unwrap());
    let svg = dir.path().join("proposal.svg");
    assert_eq!(
        run(&[
            "proof",
            ufo.to_str().unwrap(),
            "--layer",
            "com.runebender.proposal.spacing-test",
            "--out",
            svg.to_str().unwrap()
        ])
        .0,
        0
    );
    let installed = run(&[
        "proposal",
        "install",
        ufo.to_str().unwrap(),
        "--task",
        "spacing-test",
    ]);
    assert_eq!(
        installed.1["installed"]["installed"],
        serde_json::json!(["n"])
    );
}

#[test]
fn agent_rejects_foreground_workflows_and_malformed_scope() {
    let (dir, ufo) = scratch_ufo();
    let file = demo_graph(dir.path());
    let result = call_agent(&ufo, "graph_run", serde_json::json!({"file": file}));
    assert_eq!(result["ok"], false, "{result}");
    assert!(
        result["result"]["error"]
            .as_str()
            .unwrap()
            .contains("proposal-only")
    );
    assert_eq!(
        call_agent(&ufo, "proof", serde_json::json!({"glyphs": [42]}))["ok"],
        false
    );
    assert_eq!(
        call_agent(
            &ufo,
            "read_glyph",
            serde_json::json!({"glyph": "n", "master": "bad"})
        )["ok"],
        false
    );
}

#[test]
fn family_requires_explicit_master_and_reports_sources() {
    let (dir, ufo) = scratch_ufo();
    let file = dir.path().join("Family.designspace");
    let second = dir.path().join("Second.ufo");
    copy_dir(&ufo, &second);
    std::fs::write(&file, r#"<?xml version="1.0"?><designspace format="5.0"><axes><axis tag="wght" name="Weight" minimum="100" maximum="900" default="100"/></axes><sources><source filename="Font.ufo" name="one" stylename="One"><location><dimension name="Weight" xvalue="100"/></location></source><source filename="Second.ufo" name="two" stylename="Two"><location><dimension name="Weight" xvalue="900"/></location></source></sources></designspace>"#).unwrap();
    let (code, out) = run(&["info", file.to_str().unwrap()]);
    assert_eq!(code, 2);
    assert!(out["error"].as_str().unwrap().contains("single source"));
    let info = call_agent(&file, "project_info", serde_json::json!({}));
    assert_eq!(info["result"]["masters"].as_array().unwrap().len(), 2);
    assert_eq!(
        call_agent(&file, "read_glyph", serde_json::json!({"glyph": "n"}))["ok"],
        false
    );
    let read = call_agent(
        &file,
        "read_glyph",
        serde_json::json!({"glyph": "n", "master": 1}),
    );
    assert_eq!(read["ok"], true, "{read}");
    assert_eq!(read["result"]["master"], 1);
    assert_eq!(
        read["result"]["source"],
        second.canonicalize().unwrap().to_str().unwrap()
    );
}

#[test]
fn help_version_and_invalid_arguments_finish_without_a_window() {
    for args in [vec!["--help"], vec!["--version"], vec!["info", "--help"]] {
        let output = Command::new(env!("CARGO_BIN_EXE_runebender"))
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains("runebender"));
    }
    let (code, value) = run(&[]);
    assert_eq!(code, 2);
    assert_eq!(value["ok"], false);
    let output = Command::new(env!("CARGO_BIN_EXE_runebender"))
        .args(["--unknown-option"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn babelfont_info_and_proof_use_the_importer_without_writing_a_ufo() {
    // A copy, because this test runs a writing command on the package.
    let (_dir, package) = scratch_copy(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/babelfont/Basic.babelfont"),
    );
    let (code, result) = run(&["info", package.to_str().unwrap()]);
    assert_eq!(code, 0, "{result}");
    assert_eq!(result["family"], "Babelfont Test");
    assert_eq!(result["glyphs"], 3);
    assert!(!package.with_extension("ufo").exists());
    // Commands that write directly to a source directory remain UFO-only.
    let features = package.join("features.fea");
    let before = std::fs::read(&features).unwrap();
    let (code, _) = run(&["features", package.to_str().unwrap(), "--write"]);
    assert_ne!(code, 0);
    assert_eq!(std::fs::read(&features).unwrap(), before);
    let output = std::env::temp_dir().join(format!("babelfont-proof-{}.svg", std::process::id()));
    let (code, result) = run(&[
        "proof",
        package.to_str().unwrap(),
        "--glyphs",
        "A,A.alt",
        "--out",
        output.to_str().unwrap(),
    ]);
    assert_eq!(code, 0, "{result}");
    assert!(std::fs::read_to_string(&output).unwrap().contains("<svg"));
    std::fs::remove_file(output).unwrap();
}

#[test]
fn mcp_install_writes_every_client_config_with_the_binary_path() {
    let home = std::env::temp_dir().join(format!("runebender-mcp-install-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(home.join(".codex")).expect("home");
    std::fs::write(
        home.join(".codex/config.toml"),
        "# keep me\nmodel = \"x\"\n",
    )
    .expect("seed");
    let run_home = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_runebender"))
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("APPDATA", home.join("AppData/Roaming"))
            .arg("--json")
            .args(args)
            .output()
            .expect("the binary runs");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let value: serde_json::Value =
            serde_json::from_str(stdout.lines().last().unwrap_or("null")).expect("json");
        (output.status.code().expect("code"), value)
    };
    let (code, dry) = run_home(&["mcp", "--install", "--dry-run"]);
    assert_eq!(code, 0, "{dry}");
    assert_eq!(dry["clients"].as_array().expect("list").len(), 7);
    assert!(!home.join(".cursor/mcp.json").exists());
    assert!(!home.join(".gemini").exists());

    let google_dir = home.join(".gemini/config");
    std::fs::create_dir_all(&google_dir).expect("Antigravity config directory");
    let google_config = google_dir.join("mcp_config.json");
    let seed = r#"{"mcpServers":{"other":{"command":"keep"},"runebender":{"command":"stale"}}}"#;
    std::fs::write(&google_config, seed).expect("existing servers");
    let (code, dry) = run_home(&["mcp", "--install", "antigravity", "--dry-run"]);
    assert_eq!(code, 0, "{dry}");
    assert_eq!(dry["clients"].as_array().expect("list").len(), 1);
    assert_eq!(dry["clients"][0]["client"], "antigravity");
    assert_eq!(dry["clients"][0]["written"], false);
    assert_eq!(std::fs::read_to_string(&google_config).unwrap(), seed);

    let (code, google) = run_home(&["mcp", "--install", "antigravity"]);
    assert_eq!(code, 0, "{google}");
    let config: serde_json::Value =
        serde_json::from_slice(&std::fs::read(google_config).unwrap()).unwrap();
    let executable = std::fs::canonicalize(env!("CARGO_BIN_EXE_runebender")).unwrap();
    assert_eq!(
        config["mcpServers"]["runebender"],
        serde_json::json!({"command": executable, "args": ["mcp", "--live"]})
    );
    assert_eq!(config["mcpServers"]["other"]["command"], "keep");
    assert!(!home.join(".cursor/mcp.json").exists());

    let (code, out) = run_home(&["mcp", "--install"]);
    assert_eq!(code, 0, "{out}");
    let binary = out["command"].as_str().expect("binary");
    assert!(Path::new(binary).is_absolute());
    let cursor: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(home.join(".cursor/mcp.json")).expect("cursor"),
    )
    .expect("json");
    assert_eq!(cursor["mcpServers"]["runebender"]["command"], binary);
    assert_eq!(cursor["mcpServers"]["runebender"]["args"][1], "--live");
    let codex = std::fs::read_to_string(home.join(".codex/config.toml")).expect("codex");
    assert!(codex.starts_with("# keep me\nmodel = \"x\"\n"));
    assert!(codex.contains("[mcp_servers.runebender]"));
    assert!(home.join(".claude.json").is_file());

    let (code, again) = run_home(&["mcp", "--install", "codex"]);
    assert_eq!(code, 0);
    assert_eq!(again["clients"][0]["changed"], false);
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn features_joining_writes_one_block_and_a_second_run_changes_nothing() {
    // A copy, because the test writes `features.fea`.
    let (_dir, ufo) = scratch_copy(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/arabic/Arabic-Regular.ufo"),
    );
    let features = ufo.join("features.fea");
    let before = std::fs::read_to_string(&features).unwrap();
    // The fixture defines its own positional features and ligatures, so they are kept.
    let (code, result) = run(&["features", ufo.to_str().unwrap(), "--joining"]);
    assert_eq!(code, 0, "{result}");
    assert_eq!(result["empty"], true, "{result}");
    assert_eq!(
        result["kept"],
        serde_json::json!(["fina", "medi", "init", "rlig"])
    );
    assert_eq!(std::fs::read_to_string(&features).unwrap(), before);

    // Without its init and fina features, the block is written once.
    let mut own = String::new();
    let mut skipping = false;
    for line in before.split_inclusive('\n') {
        if line.starts_with("feature init {") || line.starts_with("feature fina {") {
            skipping = true;
        }
        if !skipping {
            own.push_str(line);
        }
        if line.starts_with("} init;") || line.starts_with("} fina;") {
            skipping = false;
        }
    }
    std::fs::write(&features, &own).unwrap();
    let (code, result) = run(&["features", ufo.to_str().unwrap(), "--joining", "--write"]);
    assert_eq!(code, 0, "{result}");
    assert_eq!(result["changed"], true, "{result}");
    assert_eq!(result["kept"], serde_json::json!(["medi", "rlig"]));
    let once = std::fs::read_to_string(&features).unwrap();
    assert!(
        once.contains("feature init {\n    script arab;\n"),
        "{once}"
    );
    assert!(once.contains("        sub beh-ar by beh-ar.init;\n"));
    let (code, result) = run(&["features", ufo.to_str().unwrap(), "--joining", "--write"]);
    assert_eq!(code, 0, "{result}");
    assert_eq!(result["changed"], false, "{result}");
    assert_eq!(std::fs::read_to_string(&features).unwrap(), once);
}

#[test]
fn incomplete_glyphs_import_blocks_preflight_and_family_publication() {
    let (scratch, _) = scratch_ufo();
    let source = scratch.path().join("Family.glyphs");
    let config = scratch.path().join("config.yaml");
    let output = scratch.path().join("export");
    let text = r#"{
.appVersion = "3260";
.formatVersion = 3;
familyName = "Test Sans";
fontMaster = ({ id = m01; name = Regular; });
glyphs = (
{ glyphname = A; layers = ({ layerId = m01; width = 500; }); unicode = 65; },
{ glyphname = B; layers = ({ layerId = m01; shapes = ({ ref = Missing; }); width = 500; }); unicode = 66; }
);
unitsPerEm = 1000;
}"#;
    std::fs::write(&source, text).unwrap();
    std::fs::write(&config, "sources: [Family.glyphs]\nbuildVariable: false\nbuildOTF: false\nbuildWebfont: false\nautohintTTF: false\n").unwrap();
    let qa = ["qa", source.to_str().unwrap(), "--profile", "preflight"];
    let export = [
        "export",
        "--config",
        config.to_str().unwrap(),
        "--out",
        output.to_str().unwrap(),
    ];
    for (code, result) in [run(&qa), run(&export)] {
        assert_ne!(code, 0, "{result}");
        let error = result["error"].as_str().unwrap();
        assert!(
            error.contains("glyphs.import.layer: B") && error.contains("Missing"),
            "{error}"
        );
    }
    assert!(!output.exists(), "no partial family published");
    std::fs::write(&source, text.replace("ref = Missing", "ref = A")).unwrap();
    let (code, result) = run(&export);
    assert_eq!(code, 0, "{result}");
}
