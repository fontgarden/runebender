// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Offline Fontspector profiles on in-memory font binaries.

use std::collections::{BTreeSet, HashSet};
use std::path::PathBuf;

use fontspector_checkapi::{
    Context, Plugin as _, Registry, StatusCode, Testable, TestableCollection, TestableType,
};
use fontspector_profile_googlefonts::GoogleFonts;
use fontspector_profile_opentype::OpenType;
use fontspector_profile_universal::Universal;
use skrifa::{FontRef, MetadataProvider as _, string::StringId};

use super::google_fonts::{Finding, QaProfile, Severity};

/// Maximum total SFNT input accepted by native family QA commands.
pub const MAX_FAMILY_BYTES: usize = 128 * 1024 * 1024;

/// Propose a safe, meaningful filename for a compiled in-memory project.
pub fn compiled_filename(bytes: &[u8]) -> PathBuf {
    let name = FontRef::new(bytes)
        .ok()
        .and_then(|font| family_filename_stem(&font, !font.axes().is_empty(), &[]).ok());
    PathBuf::from(name.as_deref().unwrap_or("font")).with_extension(if bytes.starts_with(b"OTTO") {
        "otf"
    } else {
        "ttf"
    })
}

/// Build the file stem for an exported SFNT using its PostScript name and ordered axes.
pub(crate) fn family_filename_stem(
    font: &FontRef<'_>,
    variable: bool,
    axis_order: &[String],
) -> Result<String, String> {
    let name = font
        .localized_strings(StringId::POSTSCRIPT_NAME)
        .english_or_first()
        .map(|name| name.chars().collect::<String>())
        .filter(|name| {
            !name.is_empty()
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
        })
        .ok_or("compiled font needs a PostScript name usable as an export filename")?;
    if variable {
        let mut tags = font
            .axes()
            .iter()
            .map(|axis| axis.tag().to_string())
            .collect::<Vec<_>>();
        if tags.is_empty() {
            return Err("source did not compile to a variable font".into());
        }
        if tags
            .iter()
            .any(|tag| !tag.bytes().all(|byte| byte.is_ascii_alphanumeric()))
        {
            return Err("compiled axis tag cannot be used in a family filename".into());
        }
        tags.sort_by(|left, right| {
            let position = |tag: &str| {
                axis_order
                    .iter()
                    .position(|axis| axis == tag)
                    .unwrap_or(usize::MAX)
            };
            position(left)
                .cmp(&position(right))
                .then_with(|| left.cmp(right))
        });
        let stem = name.strip_suffix("-Regular").unwrap_or(&name);
        Ok(format!("{stem}[{}]", tags.join(",")))
    } else {
        Ok(name)
    }
}

/// Run the selected profile on individual font binaries and on their family as a collection.
///
/// File names label the results and select applicable checks.
/// The implementation consumes supplied bytes and never opens the paths.
pub fn inspect(profile: QaProfile, fonts: Vec<(PathBuf, Vec<u8>)>) -> Result<Vec<Finding>, String> {
    if fonts.is_empty() {
        return Err("Fontspector needs at least one compiled font".into());
    }
    let mut registry = Registry::new();
    OpenType.register(&mut registry)?;
    let name = match profile {
        QaProfile::GoogleFonts => {
            Universal.register(&mut registry)?;
            GoogleFonts.register(&mut registry)?;
            "googlefonts"
        }
        QaProfile::Universal => {
            Universal.register(&mut registry)?;
            "universal"
        }
        QaProfile::OpenType => "opentype",
        QaProfile::Preflight => return Ok(Vec::new()),
    };
    let profile = registry
        .get_profile(name)
        .ok_or_else(|| format!("Fontspector profile {name} is missing"))?;
    let mut used_names = HashSet::new();
    let files = fonts
        .into_iter()
        .map(|(name, bytes)| {
            // Upstream matches file extensions case-sensitively.
            let mut name = name
                .file_name()
                .map(PathBuf::from)
                .ok_or("missing font file name")?;
            let suffix = if bytes.starts_with(b"OTTO") {
                "otf"
            } else {
                "ttf"
            };
            name.set_extension(suffix);
            let stem = name
                .file_stem()
                .ok_or("missing font file stem")?
                .to_os_string();
            let mut ordinal = 2;
            while !used_names.insert(name.clone()) {
                let mut unique = stem.clone();
                unique.push(format!("-{ordinal}"));
                name = PathBuf::from(unique).with_extension(suffix);
                ordinal += 1;
            }
            Ok(Testable::new_with_contents(name, bytes))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let collection = TestableCollection::from_testables(files, Some("Family".into()));
    let mut findings = Vec::new();
    for testable in collection.collection_and_files() {
        let font = match &testable {
            TestableType::Single(file) => FontRef::new(&file.contents).ok(),
            TestableType::Collection(_) => None,
        };
        let names: HashSet<String> = font
            .as_ref()
            .into_iter()
            .flat_map(|font| font.glyph_names().iter().map(|(_, name)| name.to_string()))
            .collect();
        let context = Context {
            skip_network: true,
            ..Context::default()
        };
        for (section, testable, check, context) in profile.check_order(
            &None,
            &None,
            &registry,
            context,
            serde_json::Map::new(),
            std::slice::from_ref(&testable),
        ) {
            let Some(result) = check.run(testable, &context, Some(&section)) else {
                continue;
            };
            for status in result.subresults {
                let severity = match status.severity {
                    StatusCode::Pass => Severity::Pass,
                    StatusCode::Warn => Severity::Warn,
                    StatusCode::Fail => Severity::Fail,
                    StatusCode::Skip => Severity::Skip,
                    StatusCode::Info => Severity::Info,
                    StatusCode::Error => Severity::Error,
                };
                let mut finding = Finding::new(
                    &result.check_id,
                    severity,
                    status.message.unwrap_or_else(|| result.check_name.clone()),
                );
                finding.section = Some(section.clone());
                finding.rationale = Some(result.check_rationale.clone());
                finding.file.clone_from(&result.filename);
                finding.code = status.code;
                if finding.code.as_deref() == Some("unattached-dotted-circle-marks") {
                    finding.suggested_operations.push("align_anchor".into());
                }
                if let Some(font) = &font
                    && matches!(
                        severity,
                        Severity::Fail | Severity::Warn | Severity::Error | Severity::Info
                    )
                {
                    collect_references(&mut finding, font, &names);
                }
                findings.push(finding);
            }
        }
    }
    Ok(findings)
}

// These pinned profiles report glyphs in prose, as quoted names, bullet items, and U+ scalars.
// Require exact font names for navigation and retain missing Unicode scalars as information.
fn collect_references(finding: &mut Finding, font: &FontRef<'_>, names: &HashSet<String>) {
    const LIMIT: usize = 12;
    let charmap = font.charmap();
    let glyph_names = font.glyph_names();
    let mut codepoints = BTreeSet::new();
    let mut glyphs = BTreeSet::new();
    for tail in finding.message.split("U+").skip(1) {
        let length = tail.bytes().take_while(u8::is_ascii_hexdigit).count();
        if !(4..=6).contains(&length) {
            continue;
        }
        let Ok(code) = u32::from_str_radix(&tail[..length], 16) else {
            continue;
        };
        if char::from_u32(code).is_none() || !codepoints.insert(code) {
            continue;
        }
        if let Some(name) = charmap
            .map(code)
            .filter(|id| id.to_u32() != 0)
            .and_then(|id| glyph_names.get(id))
            .map(|name| name.to_string())
        {
            glyphs.insert(name);
        }
    }
    let quoted = ['\'', '`']
        .into_iter()
        .flat_map(|quote| finding.message.split(quote).skip(1).step_by(2));
    let bullets = finding
        .message
        .lines()
        .filter_map(|line| line.trim().strip_prefix("* ")?.split_whitespace().next())
        .map(|name| name.trim_end_matches(':'));
    for candidate in quoted.chain(bullets) {
        if names.contains(candidate) {
            glyphs.insert(candidate.into());
        }
    }
    finding.references_sampled = codepoints.len() > LIMIT
        || glyphs.len() > LIMIT
        || finding
            .message
            .lines()
            .any(|line| line.trim().starts_with("... and "));
    finding.codepoints = codepoints.into_iter().take(LIMIT).collect();
    finding.glyphs = glyphs.into_iter().take(LIMIT).collect();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font::compiler::{CompiledFont, ExportCompileOptions};
    use crate::font::project::Project;
    use write_fonts::{FontBuilder, tables::post::Post};

    #[test]
    fn checks_production_named_binaries_as_a_family_offline() {
        let path =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/core/Core-Regular.ufo");
        let project = Project::load(&path).unwrap();
        let compiled = CompiledFont::export(
            project.babelfont_snapshot().unwrap(),
            ExportCompileOptions::default(),
        )
        .unwrap();
        let font = FontRef::new(&compiled.bytes).unwrap();
        let names = compiled.glyph_order.iter().map(|name| {
            if name == "A" {
                "uni0041"
            } else {
                name.as_str()
            }
        });
        let mut builder = FontBuilder::new();
        builder
            .add_table(&Post::new_v2(names))
            .unwrap()
            .copy_missing_tables(font);
        let renamed = builder.build();
        let findings = inspect(
            QaProfile::GoogleFonts,
            vec![
                ("Core-Regular.ttf".into(), renamed.clone()),
                ("Other-Regular.ttf".into(), renamed.clone()),
            ],
        )
        .unwrap();
        assert!(findings.iter().any(|f| f.file.as_deref() == Some("Family")
            && f.id == "googlefonts/family/equal_codepoint_coverage"));
        for file in ["Core-Regular.ttf", "Other-Regular.ttf"] {
            assert!(findings.iter().any(|f| f.file.as_deref() == Some(file)
                && f.id == "googlefonts/glyphsets/shape_languages"));
            #[cfg(not(target_family = "wasm"))]
            assert!(findings.iter().any(|f| f.file.as_deref() == Some(file)
                && f.id == "fontdata_namecheck"
                && f.severity == Severity::Skip));
        }
        let font = FontRef::new(&renamed).unwrap();
        let mut finding = Finding::new(
            "empty_letters",
            Severity::Fail,
            "U+0041 should be visible, but its glyph ('uni0041') is empty.",
        );
        let names = font
            .glyph_names()
            .iter()
            .map(|(_, name)| name.to_string())
            .collect();
        collect_references(&mut finding, &font, &names);
        assert_eq!(finding.codepoints, [65]);
        assert_eq!(finding.glyphs, ["uni0041"]);
    }
}
