// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Embeds fixed output colors and icon UFO glyphs for `runebender_core`.
//! Cargo runs this script before compiling the package.

use std::fs;
use std::path::{Path, PathBuf};

// Generate the list of embedded `.lilufo` icon source files included in the library.
fn embed_icons() {
    let root = Path::new("../../assets/icons/icons.lilufo");
    let glyph_dir = root.join("glyphs");
    println!("cargo::rerun-if-changed={}", root.display());
    println!(
        "cargo::rerun-if-changed={}",
        root.join("font.json").display()
    );
    println!(
        "cargo::rerun-if-changed={}",
        root.join("axes.json").display()
    );
    println!(
        "cargo::rerun-if-changed={}",
        root.join("style.json").display()
    );
    println!("cargo::rerun-if-changed={}", glyph_dir.display());
    let mut glyphs: Vec<PathBuf> = fs::read_dir(&glyph_dir)
        .expect("icon .lilufo glyph directory")
        .map(|entry| entry.expect("icon directory entry").path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .collect();
    glyphs.sort();
    assert!(!glyphs.is_empty(), "icon .lilufo has no glyphs");

    for path in &glyphs {
        println!("cargo::rerun-if-changed={}", path.display());
    }

    let font_rel = format!("/{}", root.join("font.json").display());
    let axes_rel = format!("/{}", root.join("axes.json").display());
    let style_rel = format!("/{}", root.join("style.json").display());
    let mut source = String::new();
    source.push_str(&format!(
        "pub(super) const FONT_JSON: &str = include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), {font_rel:?}));\n"
    ));
    source.push_str(&format!(
        "pub(super) const AXES_JSON: Option<&str> = Some(include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), {axes_rel:?})));\n"
    ));
    source.push_str(&format!(
        "pub(super) const STYLE_JSON: &str = include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), {style_rel:?}));\n"
    ));
    source.push_str("pub(super) const GLYPHS: &[(&str, &str)] = &[\n");
    for path in glyphs {
        let label = path
            .file_name()
            .and_then(|name| name.to_str())
            .expect("utf-8 glyph filename");
        let relative = format!("/{}", path.display());
        source.push_str(&format!(
            "    ({label:?}, include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), {relative:?}))),\n"
        ));
    }
    source.push_str("];\n");
    let output =
        PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo OUT_DIR")).join("icon_lilufo.rs");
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

// Compute the workspace Cargo.lock SHA-256 at build time so binaries do not embed the lockfile.
fn emit_cargo_lock_sha256() {
    use std::fmt::Write as _;

    use sha2::{Digest as _, Sha256};

    let path = "../../Cargo.lock";
    println!("cargo::rerun-if-changed={path}");
    let message = fs::read(path).expect("workspace Cargo.lock");
    let digest = Sha256::digest(&message);
    let mut hex = String::with_capacity("sha256:".len() + 64);
    hex.push_str("sha256:");
    for byte in digest {
        write!(hex, "{byte:02x}").unwrap();
    }
    println!("cargo::rustc-env=RUNEBENDER_CARGO_LOCK_SHA256={hex}");
}

fn main() {
    embed_output_colors();
    emit_cargo_lock_sha256();
    println!("cargo::rerun-if-changed=build.rs");
    embed_icons();
}
