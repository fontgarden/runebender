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
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];

    let path = "../../Cargo.lock";
    println!("cargo::rerun-if-changed={path}");
    let mut message = fs::read(path).expect("workspace Cargo.lock");
    let bit_len = (message.len() as u64)
        .checked_mul(8)
        .expect("Cargo.lock bit length");
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&bit_len.to_be_bytes());

    let mut state: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    for chunk in message.as_chunks::<64>().0 {
        let mut w = [0_u32; 64];
        for (index, word) in chunk.as_chunks::<4>().0.iter().enumerate() {
            w[index] = u32::from_be_bytes(*word);
        }
        for index in 16..64 {
            let s0 = w[index - 15].rotate_right(7)
                ^ w[index - 15].rotate_right(18)
                ^ (w[index - 15] >> 3);
            let s1 = w[index - 2].rotate_right(17)
                ^ w[index - 2].rotate_right(19)
                ^ (w[index - 2] >> 10);
            w[index] = w[index - 16]
                .wrapping_add(s0)
                .wrapping_add(w[index - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for index in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[index])
                .wrapping_add(w[index]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        for (slot, delta) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *slot = slot.wrapping_add(delta);
        }
    }

    let mut hex = String::with_capacity("sha256:".len() + 64);
    hex.push_str("sha256:");
    for word in state {
        use std::fmt::Write as _;
        write!(hex, "{word:08x}").unwrap();
    }
    println!("cargo::rustc-env=RUNEBENDER_CARGO_LOCK_SHA256={hex}");
}

fn main() {
    embed_output_colors();
    emit_cargo_lock_sha256();
    println!("cargo::rerun-if-changed=build.rs");
    embed_icons();
}
