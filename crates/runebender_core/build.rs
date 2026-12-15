// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Embeds fixed output colors and icon UFO glyphs for `runebender_core`.
//! Cargo runs this script before compiling the package.

use std::fs;
use std::path::{Path, PathBuf};

// Generate the list of icon GLIFs included in the library.
fn embed_icons() {
    let glyph_dir = Path::new("../../assets/icons/icons.ufo/glyphs");
    println!("cargo::rerun-if-changed={}", glyph_dir.display());
    let mut glifs: Vec<PathBuf> = fs::read_dir(glyph_dir)
        .expect("icon UFO glyph directory")
        .map(|entry| entry.expect("icon directory entry").path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "glif")
        })
        .collect();
    glifs.sort();
    assert!(!glifs.is_empty(), "icon UFO has no glyphs");

    let mut source = String::from("pub(super) const GLIFS: &[&[u8]] = &[\n");
    for path in glifs {
        let relative = format!("/{}", path.display());
        source.push_str(&format!(
            "    include_bytes!(concat!(env!(\"CARGO_MANIFEST_DIR\"), {relative:?})),\n"
        ));
    }
    source.push_str("];\n");
    let output =
        PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo OUT_DIR")).join("icon_glifs.rs");
    fs::write(output, source).expect("write embedded icon list");
}

// Generate typed constants so a misspelled token fails at compile time.
// The browser shell reads the same TOML before the Rust runtime starts.
fn embed_output_colors() {
    use std::fmt::Write as _;
    let path = "../../assets/data/output-colors.toml";
    println!("cargo::rerun-if-changed={path}");
    let colors = fs::read_to_string(path)
        .expect("output colors")
        .parse::<toml::Table>()
        .expect("output colors TOML");
    let mut source = String::new();
    for (group, values) in colors {
        let entries = values.as_table().expect("output color section");
        assert!(
            matches!(group.as_str(), "proof" | "shell"),
            "unknown output colors section [{group}]"
        );
        writeln!(source, "/// Shared {group} tokens.\npub mod {group} {{").unwrap();
        for (key, value) in entries {
            assert!(
                key.starts_with(|c: char| c.is_ascii_uppercase())
                    && key.bytes().all(|c| c.is_ascii_uppercase() || c == b'_'),
                "expected an uppercase token for {group}.{key}"
            );
            let item = match value {
                toml::Value::String(css) => {
                    assert!(
                        matches!(css.as_str(), "black" | "white")
                            || css
                                .strip_prefix('#')
                                .is_some_and(|hex| matches!(hex.len(), 3 | 6)
                                    && hex.bytes().all(|c| c.is_ascii_hexdigit())),
                        "invalid CSS color for {group}.{key}"
                    );
                    format!("&str = {css:?}")
                }
                toml::Value::Array(_) if group == "proof" => {
                    let bytes: Vec<u8> = value.clone().try_into().expect("proof color");
                    assert!(
                        matches!(bytes.len(), 3 | 4),
                        "expected RGB or RGBA for {group}.{key}"
                    );
                    format!("[u8; {}] = {bytes:?}", bytes.len())
                }
                _ => panic!("invalid output colors token {group}.{key}"),
            };
            writeln!(source, "/// `{group}.{key}`\npub const {key}: {item};").unwrap();
        }
        source.push_str("}\n");
    }
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo OUT_DIR"));
    fs::write(out.join("output_colors.rs"), source).expect("write output colors");
}

fn main() {
    embed_output_colors();
    println!("cargo::rerun-if-changed=build.rs");
    embed_icons();
}
