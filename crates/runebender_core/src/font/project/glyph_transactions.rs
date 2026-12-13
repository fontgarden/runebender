// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Guarded Project transactions for whole-glyph lifecycle operations.

use super::*;
use crate::font::CanonicalSourceStructureSnapshot;

/// Why a canonical whole-glyph transaction could not commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GlyphTransactionError {
    /// The requested edit is invalid for the captured document.
    Invalid(String),
    /// Canonical structure changed after the transaction was prepared.
    Stale,
}

impl std::fmt::Display for GlyphTransactionError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(message) => formatter.write_str(message),
            Self::Stale => formatter.write_str("canonical glyph structure changed after capture"),
        }
    }
}

impl std::error::Error for GlyphTransactionError {}

#[derive(Clone, Debug)]
enum HistoryUpdate {
    Add,
    Duplicate,
    Remove(String),
    Rename { old: String, new: String },
}

/// One fully staged whole-glyph replacement guarded by its canonical base.
#[derive(Clone, Debug)]
pub struct CanonicalGlyphTransaction {
    base: CanonicalSourceStructureSnapshot,
    replacement: CanonicalSourceStructureSnapshot,
    affected_layers: Vec<GlyphLayerAddress>,
    history: HistoryUpdate,
}

impl Project {
    /// Prepare an empty glyph in every source without changing the project.
    pub fn begin_add_glyph(
        &self,
        name: &str,
        width: f64,
        unicode: Option<u32>,
    ) -> Result<CanonicalGlyphTransaction, GlyphTransactionError> {
        let name = name.trim();
        let base = self.variable.source_structure_snapshot();
        let active_layer = self
            .document_sources()
            .nth(self.active)
            .expect("active source exists")
            .default_layer();
        if name.is_empty() || base.has_layer(name, &active_layer) {
            return Ok(CanonicalGlyphTransaction {
                replacement: base.clone(),
                base,
                affected_layers: Vec::new(),
                history: HistoryUpdate::Add,
            });
        }
        let codepoint = unicode.and_then(char::from_u32).or_else(|| {
            (name.chars().count() == 1)
                .then(|| name.chars().next())
                .flatten()
        });
        let mut replacement = base.clone();
        let affected_layers = replacement
            .add_empty_glyph(name, width, codepoint)
            .map_err(GlyphTransactionError::Invalid)?;
        Ok(CanonicalGlyphTransaction {
            base,
            replacement,
            affected_layers,
            history: HistoryUpdate::Add,
        })
    }

    /// Prepare a duplicate with a fresh glyph identity and the first free numeric suffix.
    pub fn begin_duplicate_glyph(
        &self,
        source: &str,
    ) -> Result<(String, CanonicalGlyphTransaction), GlyphTransactionError> {
        let active_layer = self
            .document_sources()
            .nth(self.active)
            .expect("active source exists")
            .default_layer();
        if self.document_layer(source, &active_layer).is_none() {
            return Err(GlyphTransactionError::Invalid(format!(
                "missing glyph {source:?}"
            )));
        }
        let stem = source.split('.').next().unwrap_or(source);
        let mut counter = 1;
        let mut name = format!("{stem}.{counter:03}");
        while self.document_glyph(&name).is_some() {
            counter += 1;
            name = format!("{stem}.{counter:03}");
        }
        let base = self.variable.source_structure_snapshot();
        let mut replacement = base.clone();
        let affected_layers = replacement
            .duplicate_glyph(source, &name)
            .map_err(GlyphTransactionError::Invalid)?;
        Ok((
            name,
            CanonicalGlyphTransaction {
                base,
                replacement,
                affected_layers,
                history: HistoryUpdate::Duplicate,
            },
        ))
    }

    /// Prepare every missing glyph as one atomic canonical transaction.
    pub fn begin_add_missing_glyphs(
        &self,
        targets: &[(String, Option<u32>)],
        width: f64,
    ) -> Result<(usize, Option<CanonicalGlyphTransaction>), GlyphTransactionError> {
        let base = self.variable.source_structure_snapshot();
        let mut replacement = base.clone();
        let active_layer = self
            .document_sources()
            .nth(self.active)
            .expect("active source exists")
            .default_layer();
        let mut affected_layers = Vec::new();
        let mut added = 0;
        for (name, unicode) in targets {
            let name = name.trim();
            if name.is_empty() || replacement.has_layer(name, &active_layer) {
                continue;
            }
            let codepoint = unicode.and_then(char::from_u32).or_else(|| {
                (name.chars().count() == 1)
                    .then(|| name.chars().next())
                    .flatten()
            });
            let added_layers = replacement
                .add_empty_glyph(name, width, codepoint)
                .map_err(GlyphTransactionError::Invalid)?;
            if !added_layers.is_empty() {
                affected_layers.extend(added_layers);
                added += 1;
            }
        }
        let transaction = (added != 0).then_some(CanonicalGlyphTransaction {
            base,
            replacement,
            affected_layers,
            history: HistoryUpdate::Add,
        });
        Ok((added, transaction))
    }

    /// Prepare removal of one glyph and its group, kerning, font-lib, rule and HOI references.
    pub fn begin_remove_glyph(
        &self,
        name: &str,
    ) -> Result<CanonicalGlyphTransaction, GlyphTransactionError> {
        let base = self.variable.source_structure_snapshot();
        let mut replacement = base.clone();
        let affected_layers = replacement
            .remove_glyph(name)
            .map_err(GlyphTransactionError::Invalid)?;
        Ok(CanonicalGlyphTransaction {
            base,
            replacement,
            affected_layers,
            history: HistoryUpdate::Remove(name.to_owned()),
        })
    }

    /// Prepare a glyph rename with component, metrics, group, kerning, font-lib, rule and HOI references updated.
    pub fn begin_rename_glyph(
        &self,
        old: &str,
        new: &str,
    ) -> Result<CanonicalGlyphTransaction, GlyphTransactionError> {
        let new = new.trim();
        let base = self.variable.source_structure_snapshot();
        let mut replacement = base.clone();
        let affected_layers = replacement
            .rename_glyph(old, new)
            .map_err(GlyphTransactionError::Invalid)?;
        Ok(CanonicalGlyphTransaction {
            base,
            replacement,
            affected_layers,
            history: HistoryUpdate::Rename {
                old: old.to_owned(),
                new: new.to_owned(),
            },
        })
    }

    /// Commit one prepared whole-glyph replacement if its complete base is still current.
    pub fn commit_glyph_transaction(
        &mut self,
        transaction: CanonicalGlyphTransaction,
    ) -> Result<DocumentEditOutcome, GlyphTransactionError> {
        let designspace_changed =
            transaction.base.designspace() != transaction.replacement.designspace();
        let source_metadata = transaction
            .base
            .source_ids()
            .iter()
            .copied()
            .filter(|source| {
                transaction.base.font_metadata(*source)
                    != transaction.replacement.font_metadata(*source)
                    || transaction.base.source_formats.get(source)
                        != transaction.replacement.source_formats.get(source)
            })
            .collect::<Vec<_>>();
        let dependency_names = match &transaction.history {
            HistoryUpdate::Remove(name) => vec![name.as_str()],
            HistoryUpdate::Rename { old, .. } => vec![old.as_str()],
            HistoryUpdate::Add | HistoryUpdate::Duplicate => transaction
                .affected_layers
                .iter()
                .map(|address| address.glyph.as_str())
                .collect(),
        };
        let dependent_layers = dependency_names
            .into_iter()
            .flat_map(|name| self.variable.dependent_component_layers(name))
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let after = sources::SourceFrame::from_snapshot(self, transaction.replacement.clone());
        let changed = self
            .variable
            .restore_source_structure_if_current(&transaction.base, transaction.replacement)
            .map_err(|_| GlyphTransactionError::Stale)?;
        if !changed {
            return Ok(DocumentEditOutcome::Unchanged {
                revision: self.variable.revision,
            });
        }
        let (before_name, after_name, label) = match transaction.history {
            HistoryUpdate::Add => (None, None, "Add glyph"),
            HistoryUpdate::Duplicate => (None, None, "Duplicate glyph"),
            HistoryUpdate::Remove(_) => (None, None, "Remove glyph"),
            HistoryUpdate::Rename { old, new } => {
                self.edit_transaction_history.rename_glyph(&old, &new);
                (Some(old), Some(new), "Rename glyph")
            }
        };
        let before = sources::SourceFrame::from_snapshot(self, transaction.base);
        self.edit_transaction_history.record_pair(
            label,
            Checkpoint::Glyphs(before, before_name),
            Checkpoint::Glyphs(after, after_name),
        );
        self.ds_dirty |= designspace_changed;
        self.mark_every_source_changed();
        Ok(DocumentEditOutcome::Changed {
            revision: self.variable.revision,
            change: DocumentChange {
                affected_layers: transaction.affected_layers,
                dependent_layers,
                source_metadata,
                geometry: true,
                metrics: true,
                metadata: true,
                compilation: true,
            },
        })
    }

    /// Add one empty glyph to every source and commit one revision.
    pub fn add_document_glyph(
        &mut self,
        name: &str,
        width: f64,
        unicode: Option<u32>,
    ) -> Result<DocumentEditOutcome, GlyphTransactionError> {
        let transaction = self.begin_add_glyph(name, width, unicode)?;
        self.commit_glyph_transaction(transaction)
    }

    /// Add all missing targets in one revision and report the number inserted.
    pub fn add_missing_document_glyphs(
        &mut self,
        targets: &[(String, Option<u32>)],
        width: f64,
    ) -> Result<(usize, DocumentEditOutcome), GlyphTransactionError> {
        let (added, transaction) = self.begin_add_missing_glyphs(targets, width)?;
        let outcome = match transaction {
            Some(transaction) => self.commit_glyph_transaction(transaction)?,
            None => DocumentEditOutcome::Unchanged {
                revision: self.variable.revision,
            },
        };
        Ok((added, outcome))
    }

    /// Duplicate a glyph across all of its layers and commit one revision.
    pub fn duplicate_document_glyph(
        &mut self,
        source: &str,
    ) -> Result<(String, DocumentEditOutcome), GlyphTransactionError> {
        let (name, transaction) = self.begin_duplicate_glyph(source)?;
        let outcome = self.commit_glyph_transaction(transaction)?;
        Ok((name, outcome))
    }

    /// Remove one glyph from the canonical document and every source projection.
    pub fn remove_document_glyph(
        &mut self,
        name: &str,
    ) -> Result<DocumentEditOutcome, GlyphTransactionError> {
        let transaction = self.begin_remove_glyph(name)?;
        self.commit_glyph_transaction(transaction)
    }

    /// Rename one logical glyph and its direct references without changing its identity.
    pub fn rename_document_glyph(
        &mut self,
        old: &str,
        new: &str,
    ) -> Result<DocumentEditOutcome, GlyphTransactionError> {
        let transaction = self.begin_rename_glyph(old, new)?;
        self.commit_glyph_transaction(transaction)
    }

    /// A glyph-set change touches every source: mark each one dirty and recheck compatibility.
    fn mark_every_source_changed(&mut self) {
        for source in &mut self.sources {
            source.dirty = true;
        }
        self.compute_compat();
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use norad::{AffineTransform, Component, Font, Glyph};

    use super::*;

    fn project() -> Project {
        let font = |width: f64| {
            let mut font = Font::new();
            let mut base = Glyph::new("A");
            base.width = width;
            base.codepoints = norad::Codepoints::new(['A']);
            base.lib
                .insert("com.example.exact".into(), plist::Value::Real(12.75));
            font.default_layer_mut().insert_glyph(base);
            let mut user = Glyph::new("Aacute");
            user.components.push(Component::new(
                norad::Name::new("A").unwrap(),
                AffineTransform::default(),
                None,
            ));
            user.lib.insert(
                crate::font::model::glyph_metadata::LEFT_METRICS_KEY.into(),
                plist::Value::String("=A+12.5".into()),
            );
            font.default_layer_mut().insert_glyph(user);
            font
        };
        let regular = font(500.125);
        let bold = font(650.875);
        let variable =
            crate::font::persistence::ufo_codec::decode_sources([&regular, &bold]).unwrap();
        let mut project = Project::from_source(SourceInput::from_font(
            regular,
            PathBuf::from("Regular.ufo"),
        ))
        .expect("valid source fixture");
        project
            .sources
            .push(SourceState::new(PathBuf::from("Bold.ufo"), false));
        project.master_names.push("Bold".into());
        project.master_locations.push(Location::new());
        project.variable = variable;
        project.compute_compat();
        project
    }

    fn metadata_project() -> Project {
        use crate::font::model::hoi_trajectories::{
            HoiAxis, HoiEasing, HoiEndpoint, HoiTrajectory, write_trajectories,
        };
        use crate::formats::metadata::lib_keys::{GLYPH_ORDER_KEY, PSNAMES_KEY};

        let original = project();
        let mut document = norad::designspace::DesignSpaceDocument::load(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/core/Core.designspace"),
        )
        .unwrap();
        document.rules.rules.push(norad::designspace::Rule {
            name: Some("lifecycle".into()),
            condition_sets: vec![norad::designspace::ConditionSet {
                conditions: vec![norad::designspace::Condition {
                    name: "Weight".into(),
                    minimum: Some(500.0),
                    maximum: None,
                }],
            }],
            substitutions: [("A", "Aacute"), ("Aacute", "A"), ("Aacute", "Aacute")]
                .map(|(name, with)| norad::designspace::Substitution {
                    name: norad::Name::new(name).unwrap(),
                    with: norad::Name::new(with).unwrap(),
                })
                .into(),
        });
        let endpoint = |source: &str, location| HoiEndpoint {
            source: source.into(),
            layer: "public.default".into(),
            location,
            contour: 0,
            point: 0,
            contour_identifier: None,
            point_identifier: None,
            outline_sha256: "0".repeat(64),
        };
        let trajectory = HoiTrajectory {
            glyph: "A".into(),
            axis: HoiAxis {
                tag: "wght".into(),
                name: "Weight".into(),
                minimum: 400.0,
                default: 400.0,
                maximum: 700.0,
                mapping: Vec::new(),
            },
            lower: endpoint("Core-Regular.ufo", 400.0),
            upper: endpoint("Core-Bold.ufo", 700.0),
            controls: [[10.0, 20.0], [30.0, 40.0]],
            easing: HoiEasing::EaseIn,
        };
        write_trajectories(&mut document.lib, &[trajectory]).unwrap();
        let mut project = Project::from_designspace(document, |filename| {
            let source = if filename == "Core-Regular.ufo" {
                SourceId(0)
            } else {
                SourceId(1)
            };
            let mut font = original.encode_ufo_source(source).unwrap();
            font.lib.insert(
                GLYPH_ORDER_KEY.into(),
                plist::Value::Array(vec!["Aacute".into(), "A".into()]),
            );
            font.lib.insert(
                PSNAMES_KEY.into(),
                plist::Value::Dictionary(
                    [
                        ("A", plist::Value::from("uni0041")),
                        ("Aacute", plist::Value::from("Aacute")),
                    ]
                    .into_iter()
                    .collect(),
                ),
            );
            Ok(SourceInput::from_font(font, PathBuf::from(filename)))
        })
        .unwrap();
        project.export_source = Some(PathBuf::from("Core.designspace"));
        project
    }

    #[test]
    fn lifecycle_metadata_survives_save_and_reopen() {
        use crate::formats::metadata::lib_keys::{GLYPH_ORDER_KEY, PSNAMES_KEY};

        let mut project = metadata_project();
        let path = std::env::temp_dir().join(format!(
            "runebender-glyph-metadata-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&path).unwrap();
        project.save_as(&path).unwrap();
        let destination = project.export_source.clone().unwrap();
        let id = project.document_glyph("A").unwrap().id();
        let change = project.rename_document_glyph("A", "A.alt").unwrap();
        assert_eq!(project.document_glyph("A.alt").unwrap().id(), id);
        let DocumentEditOutcome::Changed { change, .. } = change else {
            panic!("rename must change the document");
        };
        assert_eq!(
            change.source_metadata,
            project
                .document_sources()
                .map(|s| s.id())
                .collect::<Vec<_>>()
        );
        assert!(project.ds_dirty);
        project.save().unwrap();
        let mut reopened = Project::load(&destination).unwrap();
        let rules = reopened.document_designspace().unwrap().rules();
        assert_eq!(rules[0].substitutions[0].name, "A.alt");
        assert_eq!(rules[0].substitutions[1].replacement, "A.alt");
        assert_eq!(
            reopened
                .document_designspace()
                .unwrap()
                .hoi_trajectories()
                .unwrap()[0]
                .glyph,
            "A.alt"
        );
        for source in reopened.document_sources() {
            let font = reopened.encode_ufo_source(source.id()).unwrap();
            assert_eq!(
                font.lib[GLYPH_ORDER_KEY],
                plist::Value::Array(vec!["Aacute".into(), "A.alt".into()])
            );
            let names = font.lib[PSNAMES_KEY].as_dictionary().unwrap();
            assert_eq!(names.get("A.alt"), Some(&"uni0041".into()));
            assert!(!names.contains_key("A"));
        }
        reopened.remove_document_glyph("A.alt").unwrap();
        assert!(reopened.ds_dirty);
        reopened.save().unwrap();
        let removed = Project::load(&destination).unwrap();
        let structure = removed.document_designspace().unwrap();
        assert_eq!(
            structure.rules()[0].substitutions,
            vec![crate::font::model::designspace::CanonicalSubstitution {
                name: "Aacute".into(),
                replacement: "Aacute".into(),
            }]
        );
        assert!(structure.hoi_trajectories().unwrap().is_empty());
        for source in removed.document_sources() {
            let font = removed.encode_ufo_source(source.id()).unwrap();
            assert!(font.get_glyph("A.alt").is_none());
            assert_eq!(
                font.lib[GLYPH_ORDER_KEY],
                plist::Value::Array(vec!["Aacute".into()])
            );
            assert_eq!(
                font.lib[PSNAMES_KEY]
                    .as_dictionary()
                    .unwrap()
                    .keys()
                    .collect::<Vec<_>>(),
                vec!["Aacute"]
            );
        }
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn add_duplicate_rename_and_remove_are_canonical() {
        let mut project = project();
        let original_id = project.document_glyph("A").unwrap().id();
        let revision = project.document_revision();

        let add = project
            .begin_add_glyph("B", 600.25, Some('B' as u32))
            .unwrap();
        assert!(matches!(
            project.commit_glyph_transaction(add).unwrap(),
            DocumentEditOutcome::Changed { .. }
        ));
        assert_eq!(project.document_revision(), revision + 1);
        assert_eq!(
            project
                .document_layer(
                    "B",
                    &project.document_sources().next().unwrap().default_layer()
                )
                .unwrap()
                .width(),
            600.25
        );

        let (copy_name, copy) = project.begin_duplicate_glyph("A").unwrap();
        project.commit_glyph_transaction(copy).unwrap();
        assert_eq!(copy_name, "A.001");
        assert_ne!(
            project.document_glyph(&copy_name).unwrap().id(),
            original_id
        );
        assert_eq!(
            project
                .document_sources()
                .map(|source| {
                    project
                        .document_layer(&copy_name, &source.default_layer())
                        .unwrap()
                        .width()
                })
                .collect::<Vec<_>>(),
            vec![500.125, 650.875]
        );
        assert_eq!(
            project
                .document_glyph(&copy_name)
                .unwrap()
                .layer_ids()
                .next()
                .and_then(|id| project.document_layer(&copy_name, id))
                .unwrap()
                .codepoints()
                .count(),
            0
        );

        let rename = project.begin_rename_glyph("A", "A.alt").unwrap();
        project.commit_glyph_transaction(rename).unwrap();
        assert_eq!(project.document_glyph("A.alt").unwrap().id(), original_id);
        let source = project.document_sources().next().unwrap();
        let user = project
            .document_layer("Aacute", &source.default_layer())
            .unwrap();
        assert_eq!(user.components().next().unwrap().reference(), "A.alt");
        assert_eq!(user.metrics_key(true).unwrap(), Some("=A.alt+12.5"));

        let remove = project.begin_remove_glyph("A.alt").unwrap();
        project.commit_glyph_transaction(remove).unwrap();
        assert!(project.document_glyph("A.alt").is_none());
        assert!(project.document_glyph("A.alt").is_none());
    }

    #[test]
    fn add_missing_is_one_multi_source_revision() {
        let mut project = project();
        let revision = project.document_revision();
        let targets = vec![
            ("A".to_owned(), Some('A' as u32)),
            ("B".to_owned(), Some('B' as u32)),
            ("C".to_owned(), None),
            ("B".to_owned(), None),
        ];

        let (added, outcome) = project
            .add_missing_document_glyphs(&targets, 550.625)
            .unwrap();
        assert_eq!(added, 2);
        assert!(matches!(outcome, DocumentEditOutcome::Changed { .. }));
        assert_eq!(project.document_revision(), revision + 1);
        for source in project.document_sources() {
            assert_eq!(
                project
                    .document_layer("B", &source.default_layer())
                    .unwrap()
                    .width(),
                550.625
            );
            assert_eq!(
                project
                    .document_layer("C", &source.default_layer())
                    .unwrap()
                    .width(),
                550.625
            );
        }

        project
            .add_document_glyph("D", 550.625, Some(0x11_0000))
            .unwrap();
        let source = project.document_sources().next().unwrap();
        assert_eq!(
            project
                .document_layer("D", &source.default_layer())
                .unwrap()
                .codepoints()
                .collect::<Vec<_>>(),
            vec!['D']
        );
    }

    #[test]
    fn add_fills_a_missing_source_without_replacing_glyph_identity() {
        let mut project = project();
        let id = project.document_glyph("A").unwrap().id();
        assert!(
            project
                .remove_document_source_glyph("A", SourceId(1))
                .unwrap()
        );
        project.active = 1;
        let bold = project
            .document_source(SourceId(1))
            .unwrap()
            .default_layer();
        assert!(project.document_layer("A", &bold).is_none());
        let revision = project.document_revision();

        let outcome = project
            .add_document_glyph("A", 700.375, Some('A' as u32))
            .unwrap();
        assert!(matches!(outcome, DocumentEditOutcome::Changed { .. }));
        assert_eq!(project.document_revision(), revision + 1);
        assert_eq!(project.document_glyph("A").unwrap().id(), id);
        assert_eq!(project.document_layer("A", &bold).unwrap().width(), 700.375);
        let regular = project
            .document_source(SourceId(0))
            .unwrap()
            .default_layer();
        assert_eq!(
            project.document_layer("A", &regular).unwrap().width(),
            500.125
        );
    }

    #[test]
    fn malformed_later_source_rejects_the_whole_lifecycle_edit() {
        use crate::font::persistence::source_format::SourceFormatData;
        use crate::formats::metadata::lib_keys::PSNAMES_KEY;

        let mut project = metadata_project();
        let source = SourceId(1);
        let mut font = project.encode_ufo_source(source).unwrap();
        font.lib
            .insert(PSNAMES_KEY.into(), plist::Value::Integer(42.into()));
        let base = project.variable.source_structure_snapshot();
        let mut replacement = base.clone();
        replacement
            .source_formats
            .insert(source, SourceFormatData::from_ufo(&font));
        project
            .variable
            .restore_source_structure_if_current(&base, replacement)
            .unwrap();
        project.mark_saved();
        let before = project.variable.source_structure_snapshot();
        let revision = project.document_revision();

        assert!(project.begin_rename_glyph("A", "A.alt").is_err());
        assert_eq!(project.variable.source_structure_snapshot(), before);
        assert!(project.begin_remove_glyph("A").is_err());
        assert_eq!(project.variable.source_structure_snapshot(), before);
        assert_eq!(project.document_revision(), revision);
        assert!(!project.is_modified());
    }

    #[test]
    fn rejected_and_stale_transactions_leave_state_unchanged() {
        let mut project = metadata_project();
        let revision = project.document_revision();
        let no_op = project.begin_add_glyph("A", 500.0, None).unwrap();
        assert!(matches!(
            project.commit_glyph_transaction(no_op).unwrap(),
            DocumentEditOutcome::Unchanged { .. }
        ));
        assert_eq!(project.document_revision(), revision);
        assert!(project.begin_add_glyph("bad\0name", 500.0, None).is_err());
        assert_eq!(project.document_revision(), revision);

        let transaction = project.begin_rename_glyph("A", "A.alt").unwrap();
        let source = project.document_sources().next().unwrap();
        project
            .edit_document_layer("A", &source.default_layer(), |draft| {
                draft.set_width(501.0)?;
                Ok(())
            })
            .unwrap();
        let changed_revision = project.document_revision();
        let before = project.variable.source_structure_snapshot();
        assert_eq!(
            project.commit_glyph_transaction(transaction),
            Err(GlyphTransactionError::Stale)
        );
        assert_eq!(project.document_revision(), changed_revision);
        assert_eq!(project.variable.source_structure_snapshot(), before);
        assert!(!project.ds_dirty);
        assert!(project.document_glyph("A").is_some());
        assert!(project.document_glyph("A.alt").is_none());
    }

    #[test]
    fn one_timeline_replays_interleaved_document_transactions_across_masters() {
        use crate::font::history::HistoryDirection::{Redo, Undo};

        let mut project = project();
        let address = GlyphLayerAddress {
            glyph: "A".into(),
            layer: project.document_sources().next().unwrap().default_layer(),
        };
        let mut states = vec![project.document_snapshot()];
        let mut edit = project.begin_document_layer_transaction(&address).unwrap();
        edit.draft_mut()
            .start_contour(kurbo::Point::new(12.25, 72.5))
            .unwrap();
        project.commit_document_layer_transaction(edit).unwrap();
        states.push(project.document_snapshot());

        let metadata = project.begin_document_source_metadata_history();
        assert!(project.set_feature_text("# comment from the feature editor".into()));
        assert!(project.record_document_source_metadata_history(metadata));
        states.push(project.document_snapshot());

        project.add_document_glyph("extra", 620.125, None).unwrap();
        states.push(project.document_snapshot());
        let (duplicate, _) = project.duplicate_document_glyph("A").unwrap();
        states.push(project.document_snapshot());
        project.remove_document_glyph(&duplicate).unwrap();
        states.push(project.document_snapshot());
        project
            .add_glyph_layer("A", &address.layer, "backup")
            .unwrap();
        states.push(project.document_snapshot());

        let group = project
            .begin_document_edit_transaction(
                address.layer.source,
                "Agent width",
                Vec::new(),
                vec![DocumentLayerEdit::new(
                    project.capture_document_layer(&address).unwrap(),
                    vec![DocumentEditOperation::SetWidth(605.25)],
                )],
            )
            .unwrap();
        project.commit_document_edit_transaction(group).unwrap();
        states.push(project.document_snapshot());

        for direction in [Undo, Redo, Undo, Redo] {
            let expected: Vec<_> = match direction {
                Undo => states[..states.len() - 1].iter().rev().collect(),
                Redo => states[1..].iter().collect(),
            };
            for target in expected {
                let group = project.next_document_history_group(direction).unwrap();
                project
                    .check_document_edit_history_group(group, direction)
                    .unwrap();
                project
                    .replay_document_edit_history_group(group, direction)
                    .unwrap();
                assert_eq!(&project.document_snapshot(), target);
            }
            assert!(project.next_document_history_group(direction).is_none());
        }
    }

    #[test]
    fn rename_moves_and_remove_hides_project_layer_history() {
        let mut project = metadata_project();
        let source = project.document_sources().next().unwrap();
        let old = GlyphLayerAddress {
            glyph: "A".into(),
            layer: source.default_layer(),
        };
        let source = source.id();
        let mut edit = project.begin_document_layer_transaction(&old).unwrap();
        edit.draft_mut().set_width(501.25).unwrap();
        project.commit_document_layer_transaction(edit).unwrap();
        assert_eq!(
            project
                .document_layer_history_depth(&old, crate::font::history::HistoryDirection::Undo),
            1
        );

        project.rename_document_glyph("A", "A.alt").unwrap();
        let renamed = GlyphLayerAddress {
            glyph: "A.alt".into(),
            layer: old.layer,
        };
        assert_eq!(
            project.document_layer_history_depth(
                &renamed,
                crate::font::history::HistoryDirection::Undo
            ),
            1
        );
        for (direction, width) in [
            (crate::font::history::HistoryDirection::Undo, 500.125),
            (crate::font::history::HistoryDirection::Redo, 501.25),
        ] {
            project
                .replay_document_layer_history(&renamed, direction)
                .unwrap();
            assert_eq!(
                project
                    .document_layer("A.alt", &renamed.layer)
                    .unwrap()
                    .width(),
                width
            );
            assert_eq!(
                project.document_designspace().unwrap().rules()[0].substitutions[0].name,
                "A.alt"
            );
            let font = project.encode_ufo_source(source).unwrap();
            assert_eq!(
                crate::formats::metadata::lib_keys::read_production_name(&font, "A.alt"),
                Some("uni0041".into())
            );
        }

        project.remove_document_glyph("A.alt").unwrap();
        assert_eq!(
            project.document_layer_history_depth(
                &renamed,
                crate::font::history::HistoryDirection::Undo
            ),
            0
        );
    }

    #[test]
    fn lifecycle_values_survive_source_save_and_reopen() {
        let mut project = project();
        let (copy, _) = project.duplicate_document_glyph("A").unwrap();
        project.rename_document_glyph("A", "A.alt").unwrap();
        let path = std::env::temp_dir().join(format!(
            "runebender-canonical-glyph-transaction-{}-{}.ufo",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        project
            .encode_ufo_source(SourceId(0))
            .unwrap()
            .save(&path)
            .unwrap();

        let reopened =
            Project::from_source(SourceInput::load(&path).unwrap()).expect("valid source fixture");
        let source = reopened.document_sources().next().unwrap();
        let user = reopened
            .document_layer("Aacute", &source.default_layer())
            .unwrap();
        assert_eq!(user.components().next().unwrap().reference(), "A.alt");
        assert_eq!(user.metrics_key(true).unwrap(), Some("=A.alt+12.5"));
        let copy = reopened
            .document_layer(&copy, &source.default_layer())
            .unwrap();
        assert_eq!(copy.width(), 500.125);
        assert_eq!(copy.codepoints().count(), 0);
        assert_eq!(
            reopened
                .encode_ufo_source(SourceId(0))
                .unwrap()
                .get_glyph("A.alt")
                .unwrap()
                .lib
                .get("com.example.exact"),
            Some(&plist::Value::Real(12.75))
        );

        std::fs::remove_dir_all(path).unwrap();
    }
}
