// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! OpenType feature record merging and external `.fea` updates for Glyphs write-back.

use std::collections::HashMap;
use std::path::Path;

use glyphslib::glyphs3::Glyphs3;

use crate::formats::foreign::WorkingSource;

pub(super) fn external_feature_record(path: &str) -> bool {
    path.strip_prefix("features/")
        .is_some_and(|leaf| !leaf.contains('/') && leaf.ends_with(".fea"))
}

pub(super) fn edit_external_feature_records(
    mut font: Glyphs3,
    entries: &HashMap<String, String>,
    paths: &[String],
    text: &str,
) -> Result<Vec<(String, String)>, String> {
    // The reader appends external records to each list in sorted filename order.
    let keys = |font: &Glyphs3| {
        (
            font.classes
                .iter()
                .filter(|record| !record.disabled)
                .map(|record| record.name.clone())
                .collect::<Vec<_>>(),
            font.feature_prefixes
                .iter()
                .filter(|record| !record.disabled)
                .map(|record| record.name.clone())
                .collect::<Vec<_>>(),
            font.features
                .iter()
                .filter(|record| !record.disabled)
                .map(|record| record.tag.clone())
                .collect::<Vec<_>>(),
        )
    };
    let original = keys(&font);
    if original.0.len() + original.1.len() + original.2.len() != paths.len() {
        return Err("edited features in a mixed inline and external Glyphs package remain in the UFO working copy".into());
    }
    merge_feature_records(&mut font, text)?;
    if keys(&font) != original {
        return Err("adding, removing or reordering external Glyphs feature records requires editing the package".into());
    }

    let mut classes = font.classes.iter().filter(|record| !record.disabled);
    let mut prefixes = font
        .feature_prefixes
        .iter()
        .filter(|record| !record.disabled);
    let mut features = font.features.iter().filter(|record| !record.disabled);
    let mut updates = Vec::new();
    for path in paths {
        let leaf = path
            .strip_prefix("features/")
            .expect("validated feature path");
        let code = match leaf.as_bytes().first() {
            Some(b'@') => classes.next().map(|record| record.code.as_str()),
            Some(b'_') => prefixes.next().map(|record| record.code.as_str()),
            _ => features.next().map(|record| record.code.as_str()),
        }
        .ok_or("external Glyphs feature record list does not match its package files")?;
        if code != entries[path] {
            updates.push((path.clone(), format!("{}\n", code.trim_end())));
        }
    }
    Ok(updates)
}

pub(super) fn edited_feature_text<'a>(
    sources: &'a [WorkingSource],
    before: &str,
) -> Result<Option<&'a str>, String> {
    let mut changed = sources
        .iter()
        .map(|source| source.font.features.trim())
        .filter(|text| *text != before.trim());
    let first = changed.next();
    if changed.any(|text| Some(text) != first) {
        return Err("Glyphs write-back needs one shared feature program across the masters".into());
    }
    Ok(first)
}

pub(super) fn merge_feature_records(font: &mut Glyphs3, text: &str) -> Result<(), String> {
    use fea_rs::{
        Kind, NodeOrToken,
        parse::{SourceLoadError, parse_root},
    };
    use glyphslib::common::{Feature, FeatureClass, FeaturePrefix};
    use std::sync::Arc;

    // Glyphs records can contain native constructs outside fea-rs's grammar.
    // When the original projection is unchanged, parse only complete new feature blocks.
    // Require a line boundary so appending to an unterminated comment cannot change its meaning.
    let previous = crate::formats::glyphs_import::feature_text(font);
    let suffix = text
        .trim_start()
        .strip_prefix(previous.trim())
        .filter(|rest| !previous.trim().is_empty() && rest.starts_with(['\n', '\r']))
        .map(str::trim_start)
        .filter(|rest| rest.split_whitespace().next() == Some("feature"));
    let text = suffix.unwrap_or(text);

    let root = Path::new("features.fea");
    let source: Arc<str> = text.into();
    let (tree, diagnostics) = parse_root(
        root.into(),
        None,
        Box::new(move |path: &Path| {
            if path == root {
                Ok(source.clone())
            } else {
                Err(SourceLoadError::new(
                    path.to_path_buf(),
                    std::io::Error::other("include files cannot be written back to Glyphs"),
                ))
            }
        }),
    )
    .map_err(|error| error.to_string())?;
    if diagnostics.has_errors() {
        return Err(
            "invalid feature program; edited features remain in the UFO working copy".into(),
        );
    }

    let mut classes = Vec::new();
    let mut features = Vec::new();
    let mut prefix_start = 0;
    let mut prefix_end = text.len();
    let mut last_kind = 0;
    for item in tree.root().iter_children() {
        if suffix.is_some() && !matches!(item.kind(), Kind::FeatureNode | Kind::Whitespace) {
            return Err(
                "only complete feature blocks can be appended to native Glyphs records".into(),
            );
        }
        let kind = match item.kind() {
            Kind::GlyphClassDefNode => 0,
            Kind::FeatureNode => 2,
            Kind::Comment | Kind::Whitespace | Kind::Backslash => continue,
            _ => 1,
        };
        if kind < last_kind {
            return Err(
                "edited feature records must keep classes, prefixes and features in Glyphs order"
                    .into(),
            );
        }
        if kind == 0 {
            prefix_start = item.range().end;
        } else if kind == 2 && last_kind != 2 {
            prefix_end = item.range().start;
        }
        last_kind = kind;
        if kind == 1 {
            continue;
        }
        let node = item.as_node().ok_or("missing feature record")?;
        let (open, close, name_kind) = if kind == 0 {
            (Kind::LSquare, Kind::RSquare, Kind::NamedGlyphClass)
        } else {
            (Kind::LBrace, Kind::RBrace, Kind::Tag)
        };
        let mut children = node.iter_children();
        let name = children
            .find(|part| part.kind() == name_kind)
            .and_then(NodeOrToken::token_text)
            .ok_or("missing feature record name")?;
        let start = node
            .iter_tokens()
            .find(|part| part.kind == open)
            .ok_or("unsupported feature record body")?
            .range()
            .end;
        let end = node
            .iter_tokens()
            .filter(|part| part.kind == close)
            .last()
            .ok_or("unclosed feature record")?
            .range()
            .start;
        let code = text
            .get(start..end)
            .ok_or("invalid feature record range")?
            .trim()
            .to_owned();
        if kind == 0 {
            let name = name.trim_start_matches('@');
            let mut record = font
                .classes
                .iter()
                .find(|record| record.name == name && !record.disabled)
                .cloned()
                .unwrap_or_else(|| FeatureClass {
                    name: name.to_owned(),
                    ..Default::default()
                });
            if record.code.trim() != code {
                record.code = code;
                record.automatic = false;
            }
            classes.push(record);
        } else if suffix.is_some() {
            if node
                .iter_children()
                .any(|part| part.kind() == Kind::UseExtensionKw)
            {
                return Err(
                    "Glyphs feature records cannot represent useExtension on a feature block"
                        .into(),
                );
            }
            features.push(Feature {
                tag: name.to_owned(),
                code,
                ..Default::default()
            });
        } else {
            let occurrence = features
                .iter()
                .filter(|record: &&Feature| record.tag == name)
                .count();
            let mut record = font
                .features
                .iter()
                .filter(|record| record.tag == name && !record.disabled)
                .nth(occurrence)
                .cloned()
                .unwrap_or_else(|| Feature {
                    tag: name.to_owned(),
                    ..Default::default()
                });
            if record.code.trim() != code {
                record.code = code;
                record.automatic = false;
            }
            features.push(record);
        }
    }
    if suffix.is_some() {
        font.features.extend(features);
        return Ok(());
    }
    let prefix_text = text[prefix_start..prefix_end].trim();
    let before_prefixes = font
        .feature_prefixes
        .iter()
        .filter(|record| !record.disabled)
        .map(|record| record.code.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    if before_prefixes.trim() != prefix_text {
        let mut active = font
            .feature_prefixes
            .iter()
            .filter(|record| !record.disabled);
        let first = active.next().cloned();
        if active.next().is_some() {
            return Err(
                "cannot assign the edited feature program to multiple Glyphs prefixes".into(),
            );
        }
        font.feature_prefixes.retain(|record| record.disabled);
        if !prefix_text.is_empty() {
            let mut record = first.unwrap_or_else(|| FeaturePrefix {
                name: "Runebender".into(),
                ..Default::default()
            });
            record.automatic = false;
            record.code = prefix_text.into();
            font.feature_prefixes.push(record);
        }
    }
    classes.extend(font.classes.drain(..).filter(|record| record.disabled));
    features.extend(font.features.drain(..).filter(|record| record.disabled));
    font.classes = classes;
    font.features = features;
    Ok(())
}
