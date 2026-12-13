// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Edit one disposable source for `scripts/font_corpus.py` and check the reopened width.

use runebender_core::font::project::Project;
use runebender_editor::{EditSession, EditorCommand};
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new("--edit-copy")) {
        return Err("expected --edit-copy PATH GLYPH".into());
    }
    let path = PathBuf::from(args.next().ok_or("missing source copy")?);
    let glyph = args
        .next()
        .ok_or("missing glyph")?
        .into_string()
        .map_err(|_| "invalid glyph")?;
    let open = || -> Result<_, Box<dyn std::error::Error>> {
        let mut session = EditSession::new(Project::load(&path)?);
        session.execute(EditorCommand::OpenGlyph {
            glyph: glyph.clone(),
        })?;
        Ok(session)
    };
    let edit = EditorCommand::SetAdvanceWidth { width: 777.0 };
    let mut session = open()?;
    if !session.execute(edit.clone())?.changed {
        return Err("no width change".into());
    }
    session.project_mut().save()?;
    drop(session);
    if open()?.execute(edit)?.changed {
        return Err("advance did not survive reopen".into());
    }
    Ok(())
}
