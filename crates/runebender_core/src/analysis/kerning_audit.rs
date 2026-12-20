// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Kerning hygiene auditing and curated pair-review queue generation.
//!
//! This module reads canonical [`Project`] kerning and group metadata to detect redundant
//! exceptions, safe-to-purge zero pairs, dangling participants, and cross-master group
//! mismatches.
//! It also builds a filtered review queue of high-impact kerning pairs for interactive editing.

use std::collections::{BTreeSet, HashMap, HashSet};

use crate::font::canonical_metadata::{
    CanonicalFontMetadata, FIRST_KERN_GROUP_PREFIX, KerningParticipant, KerningSide,
    SECOND_KERN_GROUP_PREFIX,
};
use crate::font::project::{Project, SourceView};

const EPSILON: f64 = 1e-6;

/// Summary of kerning table hygiene and cross-master kerning-group consistency.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct KerningAuditReport {
    /// Total number of kerning pairs stored in the audited source.
    pub total_pairs: usize,
    /// Glyph-level or half-group exception pairs matching their inherited group fallback within
    /// `1e-6`.
    pub redundant_pairs: Vec<(String, String, f64)>,
    /// Pairs with an absolute value below `1e-6` that do not override a non-zero group value.
    pub zero_pairs: Vec<(String, String)>,
    /// Pairs referencing a glyph or kerning group that does not exist in the audited source.
    pub missing_participant_pairs: Vec<(String, String)>,
    /// Glyphs whose `public.kern1.*` or `public.kern2.*` group assignment differs across masters.
    pub cross_master_group_conflicts: Vec<String>,
}

impl KerningAuditReport {
    /// Compact single-line summary suitable for inspector status display.
    pub fn summary_line(&self) -> String {
        let pair_noun = if self.total_pairs == 1 {
            "pair"
        } else {
            "pairs"
        };
        if self.redundant_pairs.is_empty()
            && self.zero_pairs.is_empty()
            && self.missing_participant_pairs.is_empty()
            && self.cross_master_group_conflicts.is_empty()
        {
            return format!("Kerning clean · {} {pair_noun}", self.total_pairs);
        }

        let mut parts = vec![format!("{} {pair_noun}", self.total_pairs)];
        if !self.redundant_pairs.is_empty() {
            parts.push(format!("{} redundant", self.redundant_pairs.len()));
        }
        if !self.zero_pairs.is_empty() {
            let count = self.zero_pairs.len();
            let noun = if count == 1 { "zero" } else { "zeros" };
            parts.push(format!("{count} {noun}"));
        }
        if !self.missing_participant_pairs.is_empty() {
            parts.push(format!("{} missing", self.missing_participant_pairs.len()));
        }
        if !self.cross_master_group_conflicts.is_empty() {
            let count = self.cross_master_group_conflicts.len();
            let noun = if count == 1 { "conflict" } else { "conflicts" };
            parts.push(format!("{count} group {noun}"));
        }
        parts.join(" · ")
    }
}

/// One curated pair in the interactive kerning review queue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KerningQueuePair {
    /// Glyph name of the first participant in the font.
    pub first: String,
    /// Glyph name of the second participant in the font.
    pub second: String,
    /// Contextual spacing string containing the pair for text-mode kerning.
    pub context: String,
}

/// Audit kerning pairs in `active_source_index` and group parity across every master in `project`.
pub fn audit_kerning(project: &Project, active_source_index: usize) -> KerningAuditReport {
    let Some(source_id) = project.source_id(active_source_index) else {
        return KerningAuditReport::default();
    };
    let Some(metadata) = project.document_font_metadata(source_id) else {
        return KerningAuditReport::default();
    };

    let raw_pairs: HashMap<(&str, &str), f64> = metadata
        .kerning_pairs()
        .map(|(left, right, value)| ((left.as_raw_name(), right.as_raw_name()), value))
        .collect();

    // Preserve deterministic `BTreeMap` group order like `CanonicalFontMetadata::resolved_kerning`.
    let mut kern1_groups_of: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut kern2_groups_of: HashMap<&str, Vec<&str>> = HashMap::new();
    for (group_name, members) in metadata.groups() {
        if group_name.starts_with(FIRST_KERN_GROUP_PREFIX) {
            for member in members {
                let list = kern1_groups_of.entry(member.as_str()).or_default();
                if !list.contains(&group_name.as_str()) {
                    list.push(group_name.as_str());
                }
            }
        } else if group_name.starts_with(SECOND_KERN_GROUP_PREFIX) {
            for member in members {
                let list = kern2_groups_of.entry(member.as_str()).or_default();
                if !list.contains(&group_name.as_str()) {
                    list.push(group_name.as_str());
                }
            }
        }
    }

    let default_layer = project
        .document_source(source_id)
        .map(SourceView::default_layer);
    let participant_exists = |participant: &KerningParticipant| -> bool {
        match participant {
            KerningParticipant::Glyph(name) => default_layer
                .as_ref()
                .is_some_and(|layer| project.document_layer(name, layer).is_some()),
            KerningParticipant::Group { name, .. } => metadata.groups().contains_key(name),
            KerningParticipant::Preserved(name) => {
                metadata.groups().contains_key(name)
                    || default_layer
                        .as_ref()
                        .is_some_and(|layer| project.document_layer(name, layer).is_some())
            }
        }
    };

    let mut total_pairs = 0_usize;
    let mut redundant_pairs = Vec::new();
    let mut zero_pairs = Vec::new();
    let mut missing_participant_pairs = Vec::new();

    for (left, right, value) in metadata.kerning_pairs() {
        total_pairs += 1;

        if !participant_exists(left) || !participant_exists(right) {
            missing_participant_pairs.push((
                left.as_raw_name().to_owned(),
                right.as_raw_name().to_owned(),
            ));
        }

        let (is_redundant, is_safe_zero) = classify_pair(
            left,
            right,
            value,
            metadata,
            &raw_pairs,
            &kern1_groups_of,
            &kern2_groups_of,
        );
        if is_redundant {
            redundant_pairs.push((
                left.as_raw_name().to_owned(),
                right.as_raw_name().to_owned(),
                value,
            ));
        }
        if is_safe_zero {
            zero_pairs.push((
                left.as_raw_name().to_owned(),
                right.as_raw_name().to_owned(),
            ));
        }
    }

    let cross_master_group_conflicts = find_cross_master_group_conflicts(project);

    KerningAuditReport {
        total_pairs,
        redundant_pairs,
        zero_pairs,
        missing_participant_pairs,
        cross_master_group_conflicts,
    }
}

fn classify_pair(
    left: &KerningParticipant,
    right: &KerningParticipant,
    value: f64,
    metadata: &CanonicalFontMetadata,
    raw_pairs: &HashMap<(&str, &str), f64>,
    kern1_groups_of: &HashMap<&str, Vec<&str>>,
    kern2_groups_of: &HashMap<&str, Vec<&str>>,
) -> (bool, bool) {
    match (left, right) {
        (KerningParticipant::Glyph(l), KerningParticipant::Glyph(r)) => {
            let l_groups = kern1_groups_of
                .get(l.as_str())
                .map_or(&[][..], Vec::as_slice);
            let r_groups = kern2_groups_of
                .get(r.as_str())
                .map_or(&[][..], Vec::as_slice);
            let fallback = r_groups
                .iter()
                .find_map(|&g2| raw_pairs.get(&(l.as_str(), g2)).copied())
                .or_else(|| {
                    l_groups
                        .iter()
                        .find_map(|&g1| raw_pairs.get(&(g1, r.as_str())).copied())
                })
                .or_else(|| {
                    l_groups.iter().find_map(|&g1| {
                        r_groups
                            .iter()
                            .find_map(|&g2| raw_pairs.get(&(g1, g2)).copied())
                    })
                });
            let redundant = fallback.is_some_and(|fb| (value - fb).abs() < EPSILON);
            let safe_zero = value.abs() < EPSILON && fallback.is_none_or(|fb| fb.abs() < EPSILON);
            (redundant, safe_zero)
        }
        (KerningParticipant::Glyph(l), KerningParticipant::Group { name: g2, .. }) => {
            let l_groups = kern1_groups_of
                .get(l.as_str())
                .map_or(&[][..], Vec::as_slice);
            let fallback = l_groups
                .iter()
                .find_map(|&g1| raw_pairs.get(&(g1, g2.as_str())).copied());
            let has_p3_conflict = |target: f64| -> bool {
                let Some(members) = metadata.groups().get(g2) else {
                    return false;
                };
                for member in members {
                    // A distinct direct pair overrides `(l, g2)` and stays after deletion.
                    if let Some(&direct) = raw_pairs.get(&(l.as_str(), member.as_str()))
                        && (direct - value).abs() >= EPSILON
                    {
                        continue;
                    }
                    // An earlier second-side group pair already shadows `(l, g2)`.
                    if let Some(member_g2s) = kern2_groups_of.get(member.as_str()) {
                        let shadowed = member_g2s
                            .iter()
                            .take_while(|&&candidate| candidate != g2.as_str())
                            .any(|&candidate| raw_pairs.contains_key(&(l.as_str(), candidate)));
                        if shadowed {
                            continue;
                        }
                    }
                    if let Some(p3) = l_groups
                        .iter()
                        .find_map(|&g1| raw_pairs.get(&(g1, member.as_str())).copied())
                        && (p3 - target).abs() >= EPSILON
                    {
                        return true;
                    }
                }
                false
            };
            let redundant =
                fallback.is_some_and(|fb| (value - fb).abs() < EPSILON) && !has_p3_conflict(value);
            let safe_zero = value.abs() < EPSILON
                && fallback.is_none_or(|fb| fb.abs() < EPSILON)
                && !has_p3_conflict(0.0);
            (redundant, safe_zero)
        }
        (KerningParticipant::Group { name: g1, .. }, KerningParticipant::Glyph(r)) => {
            let r_groups = kern2_groups_of
                .get(r.as_str())
                .map_or(&[][..], Vec::as_slice);
            let fallback = r_groups
                .iter()
                .find_map(|&g2| raw_pairs.get(&(g1.as_str(), g2)).copied());
            let redundant = fallback.is_some_and(|fb| (value - fb).abs() < EPSILON);
            let safe_zero = value.abs() < EPSILON && fallback.is_none_or(|fb| fb.abs() < EPSILON);
            (redundant, safe_zero)
        }
        (KerningParticipant::Group { .. }, KerningParticipant::Group { .. })
        | (KerningParticipant::Preserved(_), _)
        | (_, KerningParticipant::Preserved(_)) => (false, value.abs() < EPSILON),
    }
}

fn find_cross_master_group_conflicts(project: &Project) -> Vec<String> {
    let metadatas: Vec<&CanonicalFontMetadata> = project
        .document_sources()
        .filter_map(|source| project.document_font_metadata(source.id()))
        .collect();
    if metadatas.len() < 2 {
        return Vec::new();
    }

    let mut grouped_glyphs: BTreeSet<&str> = BTreeSet::new();
    for metadata in &metadatas {
        for (group_name, members) in metadata.groups() {
            if group_name.starts_with(FIRST_KERN_GROUP_PREFIX)
                || group_name.starts_with(SECOND_KERN_GROUP_PREFIX)
            {
                for member in members {
                    grouped_glyphs.insert(member.as_str());
                }
            }
        }
    }

    let mut conflicts = Vec::new();
    for glyph in grouped_glyphs {
        let differs_on = |side: KerningSide| {
            let baseline = metadatas[0].kerning_group(glyph, side);
            metadatas[1..]
                .iter()
                .any(|metadata| metadata.kerning_group(glyph, side) != baseline)
        };
        if differs_on(KerningSide::First) || differs_on(KerningSide::Second) {
            conflicts.push(glyph.to_owned());
        }
    }
    conflicts
}

struct QueueCandidate {
    first: char,
    first_names: &'static [&'static str],
    second: char,
    second_names: &'static [&'static str],
    prefix: &'static str,
    suffix: &'static str,
}

const CURATED_QUEUE: &[QueueCandidate] = &[
    // Latin uppercase high-impact pairs.
    QueueCandidate {
        first: 'A',
        first_names: &["A"],
        second: 'V',
        second_names: &["V"],
        prefix: "HH",
        suffix: "HH",
    },
    QueueCandidate {
        first: 'A',
        first_names: &["A"],
        second: 'W',
        second_names: &["W"],
        prefix: "HH",
        suffix: "HH",
    },
    QueueCandidate {
        first: 'A',
        first_names: &["A"],
        second: 'T',
        second_names: &["T"],
        prefix: "HH",
        suffix: "HH",
    },
    QueueCandidate {
        first: 'A',
        first_names: &["A"],
        second: 'Y',
        second_names: &["Y"],
        prefix: "HH",
        suffix: "HH",
    },
    QueueCandidate {
        first: 'F',
        first_names: &["F"],
        second: 'A',
        second_names: &["A"],
        prefix: "HH",
        suffix: "HH",
    },
    QueueCandidate {
        first: 'L',
        first_names: &["L"],
        second: 'T',
        second_names: &["T"],
        prefix: "HH",
        suffix: "HH",
    },
    QueueCandidate {
        first: 'L',
        first_names: &["L"],
        second: 'V',
        second_names: &["V"],
        prefix: "HH",
        suffix: "HH",
    },
    QueueCandidate {
        first: 'L',
        first_names: &["L"],
        second: 'Y',
        second_names: &["Y"],
        prefix: "HH",
        suffix: "HH",
    },
    QueueCandidate {
        first: 'P',
        first_names: &["P"],
        second: 'A',
        second_names: &["A"],
        prefix: "HH",
        suffix: "HH",
    },
    QueueCandidate {
        first: 'T',
        first_names: &["T"],
        second: 'A',
        second_names: &["A"],
        prefix: "HH",
        suffix: "HH",
    },
    QueueCandidate {
        first: 'V',
        first_names: &["V"],
        second: 'A',
        second_names: &["A"],
        prefix: "HH",
        suffix: "HH",
    },
    QueueCandidate {
        first: 'W',
        first_names: &["W"],
        second: 'A',
        second_names: &["A"],
        prefix: "HH",
        suffix: "HH",
    },
    QueueCandidate {
        first: 'Y',
        first_names: &["Y"],
        second: 'A',
        second_names: &["A"],
        prefix: "HH",
        suffix: "HH",
    },
    // Latin uppercase-to-lowercase pairs.
    QueueCandidate {
        first: 'T',
        first_names: &["T"],
        second: 'o',
        second_names: &["o"],
        prefix: "nn",
        suffix: "nn",
    },
    QueueCandidate {
        first: 'T',
        first_names: &["T"],
        second: 'a',
        second_names: &["a"],
        prefix: "nn",
        suffix: "nn",
    },
    QueueCandidate {
        first: 'T',
        first_names: &["T"],
        second: 'e',
        second_names: &["e"],
        prefix: "nn",
        suffix: "nn",
    },
    QueueCandidate {
        first: 'T',
        first_names: &["T"],
        second: 'r',
        second_names: &["r"],
        prefix: "nn",
        suffix: "nn",
    },
    QueueCandidate {
        first: 'T',
        first_names: &["T"],
        second: 'u',
        second_names: &["u"],
        prefix: "nn",
        suffix: "nn",
    },
    QueueCandidate {
        first: 'T',
        first_names: &["T"],
        second: 'w',
        second_names: &["w"],
        prefix: "nn",
        suffix: "nn",
    },
    QueueCandidate {
        first: 'T',
        first_names: &["T"],
        second: 'y',
        second_names: &["y"],
        prefix: "nn",
        suffix: "nn",
    },
    QueueCandidate {
        first: 'V',
        first_names: &["V"],
        second: 'a',
        second_names: &["a"],
        prefix: "nn",
        suffix: "nn",
    },
    QueueCandidate {
        first: 'V',
        first_names: &["V"],
        second: 'e',
        second_names: &["e"],
        prefix: "nn",
        suffix: "nn",
    },
    QueueCandidate {
        first: 'V',
        first_names: &["V"],
        second: 'o',
        second_names: &["o"],
        prefix: "nn",
        suffix: "nn",
    },
    QueueCandidate {
        first: 'W',
        first_names: &["W"],
        second: 'a',
        second_names: &["a"],
        prefix: "nn",
        suffix: "nn",
    },
    QueueCandidate {
        first: 'W',
        first_names: &["W"],
        second: 'e',
        second_names: &["e"],
        prefix: "nn",
        suffix: "nn",
    },
    QueueCandidate {
        first: 'W',
        first_names: &["W"],
        second: 'o',
        second_names: &["o"],
        prefix: "nn",
        suffix: "nn",
    },
    QueueCandidate {
        first: 'Y',
        first_names: &["Y"],
        second: 'a',
        second_names: &["a"],
        prefix: "nn",
        suffix: "nn",
    },
    QueueCandidate {
        first: 'Y',
        first_names: &["Y"],
        second: 'e',
        second_names: &["e"],
        prefix: "nn",
        suffix: "nn",
    },
    QueueCandidate {
        first: 'Y',
        first_names: &["Y"],
        second: 'o',
        second_names: &["o"],
        prefix: "nn",
        suffix: "nn",
    },
    // Latin lowercase high-impact pairs.
    QueueCandidate {
        first: 'a',
        first_names: &["a"],
        second: 'v',
        second_names: &["v"],
        prefix: "nn",
        suffix: "nn",
    },
    QueueCandidate {
        first: 'a',
        first_names: &["a"],
        second: 'w',
        second_names: &["w"],
        prefix: "nn",
        suffix: "nn",
    },
    QueueCandidate {
        first: 'a',
        first_names: &["a"],
        second: 'y',
        second_names: &["y"],
        prefix: "nn",
        suffix: "nn",
    },
    QueueCandidate {
        first: 'v',
        first_names: &["v"],
        second: 'a',
        second_names: &["a"],
        prefix: "nn",
        suffix: "nn",
    },
    QueueCandidate {
        first: 'v',
        first_names: &["v"],
        second: 'o',
        second_names: &["o"],
        prefix: "nn",
        suffix: "nn",
    },
    QueueCandidate {
        first: 'w',
        first_names: &["w"],
        second: 'a',
        second_names: &["a"],
        prefix: "nn",
        suffix: "nn",
    },
    QueueCandidate {
        first: 'w',
        first_names: &["w"],
        second: 'o',
        second_names: &["o"],
        prefix: "nn",
        suffix: "nn",
    },
    QueueCandidate {
        first: 'y',
        first_names: &["y"],
        second: 'a',
        second_names: &["a"],
        prefix: "nn",
        suffix: "nn",
    },
    QueueCandidate {
        first: 'y',
        first_names: &["y"],
        second: 'o',
        second_names: &["o"],
        prefix: "nn",
        suffix: "nn",
    },
    // Latin punctuation pairs.
    QueueCandidate {
        first: 'f',
        first_names: &["f"],
        second: '"',
        second_names: &["quotedbl", "uni0022"],
        prefix: "nn",
        suffix: "nn",
    },
    QueueCandidate {
        first: 'r',
        first_names: &["r"],
        second: '.',
        second_names: &["period", "uni002E"],
        prefix: "nn",
        suffix: "nn",
    },
    QueueCandidate {
        first: 'v',
        first_names: &["v"],
        second: '.',
        second_names: &["period", "uni002E"],
        prefix: "nn",
        suffix: "nn",
    },
    QueueCandidate {
        first: 'w',
        first_names: &["w"],
        second: '.',
        second_names: &["period", "uni002E"],
        prefix: "nn",
        suffix: "nn",
    },
    QueueCandidate {
        first: 'y',
        first_names: &["y"],
        second: '.',
        second_names: &["period", "uni002E"],
        prefix: "nn",
        suffix: "nn",
    },
    // Cyrillic high-impact pairs.
    QueueCandidate {
        first: '\u{0410}',
        first_names: &["A-cy", "afii10017", "uni0410"],
        second: '\u{0423}',
        second_names: &["U-cy", "afii10037", "uni0423"],
        prefix: "\u{041D}\u{041D}",
        suffix: "\u{041D}\u{041D}",
    },
    QueueCandidate {
        first: '\u{0422}',
        first_names: &["Te-cy", "afii10036", "uni0422"],
        second: '\u{0410}',
        second_names: &["A-cy", "afii10017", "uni0410"],
        prefix: "\u{041D}\u{041D}",
        suffix: "\u{041D}\u{041D}",
    },
    QueueCandidate {
        first: '\u{0413}',
        first_names: &["Ge-cy", "afii10020", "uni0413"],
        second: '\u{0414}',
        second_names: &["De-cy", "afii10021", "uni0414"],
        prefix: "\u{041D}\u{041D}",
        suffix: "\u{041D}\u{041D}",
    },
    // Greek high-impact pairs.
    QueueCandidate {
        first: '\u{0391}',
        first_names: &["Alpha", "uni0391"],
        second: '\u{03A4}',
        second_names: &["Tau", "uni03A4"],
        prefix: "\u{0397}\u{0397}",
        suffix: "\u{0397}\u{0397}",
    },
    QueueCandidate {
        first: '\u{039B}',
        first_names: &["Lambda", "uni039B"],
        second: '\u{0391}',
        second_names: &["Alpha", "uni0391"],
        prefix: "\u{0397}\u{0397}",
        suffix: "\u{0397}\u{0397}",
    },
    QueueCandidate {
        first: '\u{03A4}',
        first_names: &["Tau", "uni03A4"],
        second: '\u{03A9}',
        second_names: &["Omega", "uni03A9"],
        prefix: "\u{0397}\u{0397}",
        suffix: "\u{0397}\u{0397}",
    },
    // Arabic high-impact non-joining pairs.
    QueueCandidate {
        first: '\u{0631}',
        first_names: &["reh-ar", "uni0631", "afii57425"],
        second: '\u{0627}',
        second_names: &["alef-ar", "uni0627", "afii57415"],
        prefix: "\u{0627} ",
        suffix: " \u{0627}",
    },
    QueueCandidate {
        first: '\u{0648}',
        first_names: &["waw-ar", "uni0648", "afii57448"],
        second: '\u{0627}',
        second_names: &["alef-ar", "uni0627", "afii57415"],
        prefix: "\u{0627} ",
        suffix: " \u{0627}",
    },
    QueueCandidate {
        first: '\u{062F}',
        first_names: &["dal-ar", "uni062F", "afii57423"],
        second: '\u{0628}',
        second_names: &["beh-ar", "uni0628", "afii57416"],
        prefix: "\u{0627} ",
        suffix: " \u{0627}",
    },
];

/// Build a curated kerning review queue filtered to glyphs present in `project`.
///
/// Pairs are resolved by Unicode codepoint first and standard glyph names second, and cover
/// high-impact Latin, Cyrillic, Greek, and Arabic combinations when those glyphs exist.
pub fn default_kerning_pair_queue(project: &Project) -> Vec<KerningQueuePair> {
    let active_layer = project
        .source_id(project.active_source_index())
        .or_else(|| project.source_id(0))
        .and_then(|id| project.document_source(id))
        .map(SourceView::default_layer);

    let mut present_names: HashSet<&str> = HashSet::new();
    let mut char_to_glyph: HashMap<char, String> = HashMap::new();
    if let Some(layer) = active_layer {
        for name in project.glyph_names() {
            if let Some(view) = project.document_layer(name, &layer) {
                present_names.insert(name);
                for codepoint in view.codepoints() {
                    char_to_glyph
                        .entry(codepoint)
                        .or_insert_with(|| name.to_owned());
                }
            }
        }
    }

    let resolve = |character: char, fallback_names: &[&str]| -> Option<String> {
        if let Some(glyph) = char_to_glyph.get(&character) {
            return Some(glyph.clone());
        }
        fallback_names
            .iter()
            .find(|&&name| present_names.contains(name))
            .map(|&name| name.to_owned())
    };

    CURATED_QUEUE
        .iter()
        .filter_map(|candidate| {
            let first = resolve(candidate.first, candidate.first_names)?;
            let second = resolve(candidate.second, candidate.second_names)?;
            let context = format!(
                "{}{}{}{}",
                candidate.prefix, candidate.first, candidate.second, candidate.suffix
            );
            Some(KerningQueuePair {
                first,
                second,
                context,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::testing::fonts;

    fn fresh_project() -> Project {
        Project::new_canonical_font(PathBuf::from("AuditTest.ufo"), "AuditTest", "Regular", 400)
            .expect("canonical test project constructs")
    }

    fn edit_metadata(
        project: &mut Project,
        source_index: usize,
        edit: impl FnOnce(&mut CanonicalFontMetadata),
    ) {
        let source = project
            .source_id(source_index)
            .expect("test source index exists");
        let mut metadata = project
            .document_font_metadata(source)
            .cloned()
            .expect("test source has metadata");
        edit(&mut metadata);
        project
            .edit_document_source_metadata(source, |draft| {
                draft.set_font_metadata(metadata);
                Ok(())
            })
            .expect("test metadata update commits");
    }

    #[test]
    fn detects_redundant_glyph_and_half_group_pairs_without_flagging_exceptions() {
        let mut project = fresh_project();
        edit_metadata(&mut project, 0, |metadata| {
            metadata
                .set_kerning_group("A", KerningSide::First, Some("A"))
                .expect("set A kern1");
            metadata
                .set_kerning_group("Aacute", KerningSide::First, Some("A"))
                .expect("set Aacute kern1");
            metadata
                .set_kerning_group("V", KerningSide::Second, Some("V"))
                .expect("set V kern2");
            metadata
                .set_kerning_group("W", KerningSide::Second, Some("V"))
                .expect("set W kern2");

            let g_a = KerningParticipant::group(KerningSide::First, "A").expect("group A");
            let g_v = KerningParticipant::group(KerningSide::Second, "V").expect("group V");
            let a = KerningParticipant::glyph("A").expect("glyph A");
            let aacute = KerningParticipant::glyph("Aacute").expect("glyph Aacute");
            let v = KerningParticipant::glyph("V").expect("glyph V");
            let w = KerningParticipant::glyph("W").expect("glyph W");

            // Base group pair.
            metadata
                .set_kerning_pair(g_a.clone(), g_v.clone(), Some(-60.0))
                .expect("set group pair");
            // Redundant glyph-to-glyph pair equal to group fallback.
            metadata
                .set_kerning_pair(a.clone(), v.clone(), Some(-60.0))
                .expect("set redundant glyph pair");
            // Genuine exception that differs from the group fallback.
            metadata
                .set_kerning_pair(aacute, v, Some(-35.0))
                .expect("set genuine exception");
            // Redundant group-to-glyph half-group pair equal to group fallback.
            metadata
                .set_kerning_pair(g_a, w, Some(-60.0))
                .expect("set redundant group-to-glyph pair");
            // Redundant glyph-to-group half-group pair with no conflicting priority-3 pair.
            metadata
                .set_kerning_pair(a, g_v, Some(-60.0))
                .expect("set redundant glyph-to-group pair");
        });

        let report = audit_kerning(&project, 0);
        assert_eq!(report.total_pairs, 5, "all five pairs should be counted");
        assert_eq!(
            report.redundant_pairs,
            vec![
                ("A".to_owned(), "V".to_owned(), -60.0),
                ("A".to_owned(), "public.kern2.V".to_owned(), -60.0),
                ("public.kern1.A".to_owned(), "W".to_owned(), -60.0),
            ],
            "redundant glyph and half-group pairs should be reported"
        );
        assert!(
            report.zero_pairs.is_empty(),
            "non-zero pairs must not be flagged as zero pairs"
        );
        assert!(
            report.missing_participant_pairs.is_empty(),
            "all participants exist in the active source"
        );

        // When `(@A, W)` differs from `(@A, @V)`, `(A, @V)` shields `(A, W)` and is NOT redundant.
        edit_metadata(&mut project, 0, |metadata| {
            let g_a = KerningParticipant::group(KerningSide::First, "A").expect("group A");
            let w = KerningParticipant::glyph("W").expect("glyph W");
            metadata
                .set_kerning_pair(g_a, w, Some(-30.0))
                .expect("set differing priority-3 pair");
        });
        let shielded = audit_kerning(&project, 0);
        assert!(
            !shielded
                .redundant_pairs
                .iter()
                .any(|(left, right, _)| left == "A" && right == "public.kern2.V"),
            "glyph-to-group pair shielding a differing priority-3 pair must not be flagged"
        );
    }

    #[test]
    fn detects_safe_zero_pairs_and_missing_participants_while_keeping_zero_exceptions() {
        let mut project = fresh_project();
        edit_metadata(&mut project, 0, |metadata| {
            metadata
                .set_kerning_group("A", KerningSide::First, Some("A"))
                .expect("set A kern1");
            metadata
                .set_kerning_group("V", KerningSide::Second, Some("V"))
                .expect("set V kern2");
            metadata
                .set_kerning_group("W", KerningSide::Second, Some("V"))
                .expect("set W kern2");

            let g_a = KerningParticipant::group(KerningSide::First, "A").expect("group A");
            let g_v = KerningParticipant::group(KerningSide::Second, "V").expect("group V");
            let a = KerningParticipant::glyph("A").expect("glyph A");
            let v = KerningParticipant::glyph("V").expect("glyph V");
            let w = KerningParticipant::glyph("W").expect("glyph W");
            let t = KerningParticipant::glyph("T").expect("glyph T");
            let o = KerningParticipant::glyph("o").expect("glyph o");
            let ghost = KerningParticipant::glyph("GhostGlyph").expect("ghost glyph");
            let missing_group = KerningParticipant::group(KerningSide::First, "MissingGroup")
                .expect("missing group");

            metadata
                .set_kerning_pair(g_a.clone(), g_v, Some(-60.0))
                .expect("set non-zero group pair");
            // Explicit zero glyph exception overriding non-zero group pair (-60).
            metadata
                .set_kerning_pair(a, v.clone(), Some(0.0))
                .expect("set zero glyph exception");
            // Explicit zero half-group exception overriding non-zero group pair (-60).
            metadata
                .set_kerning_pair(g_a, w, Some(0.0))
                .expect("set zero half-group exception");
            // Ungrouped zero pair safe to purge.
            metadata
                .set_kerning_pair(t, o, Some(0.0))
                .expect("set ungrouped zero pair");
            // Pairs referencing deleted or missing glyph and group participants.
            metadata
                .set_kerning_pair(ghost, v.clone(), Some(-15.0))
                .expect("set missing glyph pair");
            metadata
                .set_kerning_pair(missing_group, v, Some(-10.0))
                .expect("set missing group pair");
        });

        let report = audit_kerning(&project, 0);
        assert_eq!(
            report.zero_pairs,
            vec![("T".to_owned(), "o".to_owned())],
            "only ungrouped zero pairs without a non-zero group fallback should be flagged"
        );
        assert_eq!(
            report.missing_participant_pairs,
            vec![
                ("GhostGlyph".to_owned(), "V".to_owned()),
                ("public.kern1.MissingGroup".to_owned(), "V".to_owned()),
            ],
            "missing glyph and group participants should both be detected"
        );
    }

    #[test]
    fn detects_cross_master_group_conflicts() {
        let mut project = Project::load(&fonts::designspace()).expect("core designspace loads");
        let clean = audit_kerning(&project, 0);
        assert!(
            clean.cross_master_group_conflicts.is_empty(),
            "matching master kerning groups should report no conflicts"
        );

        edit_metadata(&mut project, 1, |metadata| {
            metadata
                .set_kerning_group("A", KerningSide::First, Some("AltA"))
                .expect("reassign A kern1 on Bold");
            metadata
                .set_kerning_group("O", KerningSide::Second, Some("O"))
                .expect("assign O kern2 only on Bold");
        });

        let report = audit_kerning(&project, 0);
        assert_eq!(
            report.cross_master_group_conflicts,
            vec!["A".to_owned(), "O".to_owned()],
            "divergent kern1 and kern2 group assignments across masters should be reported"
        );
        assert!(
            report.summary_line().contains("2 group conflicts"),
            "summary line should report cross-master group conflicts: {}",
            report.summary_line()
        );
    }

    #[test]
    fn builds_filtered_multilingual_kerning_pair_queue() {
        let mut project = fresh_project();
        let latin_queue = default_kerning_pair_queue(&project);
        assert!(
            !latin_queue.is_empty(),
            "GF Latin Core template should produce curated Latin pairs"
        );
        assert_eq!(
            latin_queue[0],
            KerningQueuePair {
                first: "A".to_owned(),
                second: "V".to_owned(),
                context: "HHAVHH".to_owned(),
            },
            "queue should start with AV in HHAVHH context"
        );
        assert!(
            latin_queue.iter().any(|pair| {
                pair.first == "T" && pair.second == "o" && pair.context == "nnTonn"
            }),
            "queue should include mixed-case To pair"
        );
        assert!(
            latin_queue.iter().any(|pair| {
                pair.first == "f" && pair.second == "quotedbl" && pair.context == "nnf\"nn"
            }),
            "queue should resolve punctuation pairs by Unicode codepoint"
        );
        assert!(
            latin_queue.iter().any(|pair| {
                pair.first == "r" && pair.second == "period" && pair.context == "nnr.nn"
            }),
            "queue should include r. punctuation pair"
        );
        assert!(
            !latin_queue.iter().any(|pair| {
                pair.first == "Alpha" || pair.first == "A-cy" || pair.first == "reh-ar"
            }),
            "absent Cyrillic, Greek, and Arabic glyphs must be filtered out"
        );

        // Add Cyrillic, Greek, and Arabic glyphs and verify their pairs appear.
        for (name, cp) in [
            ("A-cy", 0x0410_u32),
            ("U-cy", 0x0423_u32),
            ("Te-cy", 0x0422_u32),
            ("Ge-cy", 0x0413_u32),
            ("De-cy", 0x0414_u32),
            ("Alpha", 0x0391_u32),
            ("Tau", 0x03A4_u32),
            ("Lambda", 0x039B_u32),
            ("Omega", 0x03A9_u32),
            ("reh-ar", 0x0631_u32),
            ("alef-ar", 0x0627_u32),
            ("waw-ar", 0x0648_u32),
            ("dal-ar", 0x062F_u32),
            ("beh-ar", 0x0628_u32),
        ] {
            project
                .add_document_glyph(name, 600.0, Some(cp))
                .expect("add script test glyph");
        }
        let multi_queue = default_kerning_pair_queue(&project);
        assert!(
            multi_queue
                .iter()
                .any(|pair| pair.first == "A-cy" && pair.second == "U-cy"),
            "Cyrillic АУ pair should appear when present"
        );
        assert!(
            multi_queue
                .iter()
                .any(|pair| pair.first == "Alpha" && pair.second == "Tau"),
            "Greek ΑΤ pair should appear when present"
        );
        assert!(
            multi_queue
                .iter()
                .any(|pair| pair.first == "reh-ar" && pair.second == "alef-ar"),
            "Arabic را pair should appear when present"
        );
        assert!(
            multi_queue
                .iter()
                .any(|pair| pair.first == "waw-ar" && pair.second == "alef-ar"),
            "Arabic وا pair should appear when present"
        );
        assert!(
            multi_queue
                .iter()
                .any(|pair| pair.first == "dal-ar" && pair.second == "beh-ar"),
            "Arabic دب pair should appear when present"
        );

        let arabic = Project::load(&fonts::arabic_regular_ufo()).expect("arabic fixture loads");
        let arabic_queue = default_kerning_pair_queue(&arabic);
        assert!(
            arabic_queue
                .iter()
                .any(|pair| pair.first == "reh-ar" && pair.second == "alef-ar"),
            "arabic fixture should include reh-ar + alef-ar"
        );
        assert!(
            arabic_queue
                .iter()
                .any(|pair| pair.first == "dal-ar" && pair.second == "beh-ar"),
            "arabic fixture should include dal-ar + beh-ar"
        );
        assert!(
            !arabic_queue.iter().any(|pair| pair.first == "waw-ar"),
            "arabic fixture omits waw-ar so وا must be filtered out"
        );
    }
}
