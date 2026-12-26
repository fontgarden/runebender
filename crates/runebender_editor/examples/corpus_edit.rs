// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Edit a disposable source for `scripts/font_corpus.py` and check the reopened records.
//! Both modes write to the supplied path. Only use copies in isolated directories.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use kurbo::{Affine, Point, Vec2};
use runebender_core::font::canonical_metadata::KerningParticipant;
use runebender_core::font::project::Project;
use runebender_core::font::variable::LayerId;
use runebender_editor::{EditSession, EditorCommand, ScenePointKind};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
type Report = BTreeMap<&'static str, String>;

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let mode = args.next().ok_or("expected --edit-copy or --exercise")?;
    let path = PathBuf::from(args.next().ok_or("missing source copy")?);
    let glyph = args
        .next()
        .ok_or("missing glyph")?
        .into_string()
        .map_err(|_| "invalid glyph")?;
    if mode == "--exercise" {
        let mut report = Report::new();
        let result = exercise(&path, &glyph, &mut report);
        if let Err(error) = &result {
            report.insert("exercise", format!("failed: {error}"));
        }
        println!("{}", serde_json::to_string(&report)?);
        result?;
        if report.values().any(|status| status.starts_with("failed:")) {
            return Err("one or more edits did not survive reopening".into());
        }
        return Ok(());
    }
    if mode != "--edit-copy" {
        return Err("expected --edit-copy or --exercise".into());
    }
    let edit = EditorCommand::SetAdvanceWidth { width: 777.0 };
    let mut session = open(&path, &glyph)?;
    if !session.execute(edit.clone())?.changed {
        return Err("no width change".into());
    }
    session.project_mut().save()?;
    drop(session);
    if open(&path, &glyph)?.execute(edit)?.changed {
        return Err("advance did not survive reopen".into());
    }
    Ok(())
}

fn open(path: &Path, glyph: &str) -> Result<EditSession> {
    let mut session = EditSession::new(Project::load(path)?);
    session.execute(EditorCommand::OpenGlyph {
        glyph: glyph.into(),
    })?;
    Ok(session)
}

fn check(report: &mut Report, operation: &'static str, matches: bool) {
    report.insert(
        operation,
        if matches {
            "passed"
        } else {
            "failed: unexpected value"
        }
        .into(),
    );
}

fn layer(project: &Project) -> Result<LayerId> {
    Ok(project
        .document_sources()
        .nth(project.active_source_index())
        .ok_or("missing active source")?
        .default_layer())
}

fn move_point(session: &mut EditSession, report: &mut Report) -> Result<()> {
    let original = session.scene();
    let Some(target) = original
        .contours
        .iter()
        .flat_map(|c| &c.points)
        .find(|p| p.kind != ScenePointKind::OffCurve)
    else {
        for op in ["point_move", "undo", "redo"] {
            report.insert(op, "skipped: no on-curve point".into());
        }
        return Ok(());
    };
    session.execute(EditorCommand::SelectPoints {
        points: vec![target.target],
    })?;
    let selected = session.scene();
    session.execute(EditorCommand::TranslatePoints {
        points: Vec::new(),
        dx: 3.0,
        dy: 2.0,
        independent: true,
    })?;
    let moved = session.scene();
    let point = &moved.contours[target.target.contour].points[target.target.point];
    if point.pos != target.pos + Vec2::new(3.0, 2.0) {
        return Err("selected point did not move by the requested delta".into());
    }
    session.execute(EditorCommand::Undo)?;
    check(report, "undo", session.scene() == selected);
    session.execute(EditorCommand::Redo)?;
    check(report, "redo", session.scene() == moved);
    session.execute(EditorCommand::ClearSelection)?;
    Ok(())
}

fn edit_component(
    project: &mut Project,
    layer: &LayerId,
) -> Result<Option<(String, String, Affine)>> {
    let component = project
        .glyph_names()
        .filter_map(|name| {
            let component = project.document_layer(name, layer)?.components().next()?;
            Some((
                name.to_owned(),
                component.reference().to_owned(),
                component.id(),
                component.transform(),
            ))
        })
        .min_by(|a, b| a.0.cmp(&b.0));
    let Some((name, base, id, matrix)) = component else {
        return Ok(None);
    };
    let transform = Affine::translate((2.0, 0.0)) * matrix;
    project.edit_document_layer(&name, layer, |draft| {
        draft.set_component_transform(id, transform)?;
        Ok(())
    })?;
    Ok(Some((name, base, transform)))
}

fn exercise(path: &Path, glyph: &str, report: &mut Report) -> Result<()> {
    let mut session = open(path, glyph)?;
    move_point(&mut session, report)?;
    let expected = session.scene();
    let project = session.project_mut();
    let address = layer(project)?;
    let anchor = project
        .document_layer(glyph, &address)
        .ok_or("missing glyph")?
        .anchors()
        .next()
        .map(|a| (a.id(), a.name().to_owned(), a.position()));
    let (name, position) = match &anchor {
        Some((_, name, pos)) => (name.clone(), *pos + Vec2::new(5.0, 3.0)),
        None => ("rbCorpus".to_string(), Point::new(123.0, 456.0)),
    };
    project.edit_document_layer(glyph, &address, |draft| {
        if let Some((id, _, _)) = anchor {
            draft.set_anchor_position(id, position)?;
        } else {
            draft.add_anchor(name.clone(), position)?;
        }
        Ok(())
    })?;
    let component = edit_component(project, &address)?;

    let mut metadata = project
        .document_font_metadata(address.source)
        .ok_or("missing source metadata")?
        .clone();
    let side = KerningParticipant::glyph(glyph)?;
    let value = metadata.resolved_kerning(glyph, glyph).unwrap_or_default() - 11.0;
    metadata.set_kerning_pair(side.clone(), side, Some(value))?;
    project.edit_document_source_metadata(address.source, |draft| {
        draft.set_font_metadata(metadata);
        Ok(())
    })?;

    let active = project.active_source_index();
    if project.select_source(usize::from(active == 0)) {
        let changed = layer(project)? != address;
        let back = project.select_source(active);
        check(
            report,
            "master_switch",
            changed && back && session.scene() == expected,
        );
    } else {
        report.insert("master_switch", "skipped: single master".into());
    }
    let project = session.project_mut();
    let default = project
        .document_sources()
        .find(|s| s.location().values().all(|v| v.abs() < 1e-9))
        .ok_or("missing default source")?
        .id();
    let code = format!("pos {glyph} 7;");
    // A Designspace can carry master-specific adjustments within otherwise
    // shared feature programs. Append the test lookup to each nonempty program
    // without replacing one master's source text with another's.
    let programs: Vec<_> = project
        .document_sources()
        .filter_map(|source| {
            let text = project.document_feature_text(source.id())?;
            (source.id() == default || !text.trim().is_empty()).then(|| {
                (
                    source.id(),
                    format!("{text}\nfeature RBqa {{ {code} }} RBqa;\n"),
                )
            })
        })
        .collect();
    if programs.is_empty() {
        return Err("missing feature text".into());
    }
    for (source, program) in programs {
        project.edit_document_source_metadata(source, |draft| {
            draft.set_feature_text(program);
            Ok(())
        })?;
    }
    project.save()?;
    drop(session);
    let reopened = open(path, glyph)?;
    if !report.contains_key("point_move") {
        check(report, "point_move", reopened.scene() == expected);
    }
    let project = reopened.project();
    let address = layer(project)?;
    check(
        report,
        "anchor",
        project.document_layer(glyph, &address).is_some_and(|l| {
            l.anchors()
                .any(|a| a.name() == name && a.position() == position)
        }),
    );
    if let Some((name, base, transform)) = component {
        check(
            report,
            "component",
            project
                .document_layer(&name, &address)
                .and_then(|l| l.components().next())
                .is_some_and(|c| c.reference() == base && c.transform() == transform),
        );
    } else {
        report.insert("component", "skipped: no component".into());
    }
    check(
        report,
        "kerning",
        project
            .document_font_metadata(address.source)
            .and_then(|m| m.resolved_kerning(glyph, glyph))
            .is_some_and(|actual| (actual - value).abs() < 1e-9),
    );

    check(
        report,
        "features",
        project.document_sources().any(|s| {
            project
                .document_feature_text(s.id())
                .is_some_and(|text| text.contains("feature RBqa") && text.contains(&code))
        }),
    );
    Ok(())
}
