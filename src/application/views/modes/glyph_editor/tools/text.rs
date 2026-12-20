// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The text tool: caret placement, typing, IME composition and the clipboard.

use super::super::*;
use masonry::core::KeyboardEvent;

pub(in super::super) fn begin_kern(editor: &mut EditorWidget, at: Point) -> bool {
    let Some(text) = editor.text.as_ref() else {
        return false;
    };
    let Some((index, _)) = text.glyph_hit(at) else {
        return false;
    };
    let Some((a, b, boundary, rtl, original)) = text.buffer.drag_pair(index) else {
        return false;
    };
    let scope = editor
        .field
        .filter(|&f| {
            matches!(f, MetricField::KernLeft | MetricField::KernRight)
                && editor
                    .kern_pair(f)
                    .is_some_and(|(x, y, _)| (x, y) == (a, b))
        })
        .map_or_else(|| text.buffer.kern_scope(a, b), |_| editor.kern_groups);
    let [ga, gb] = text.buffer.pair_groups(a, b);
    editor.drag = Drag::Kern {
        grabbed: index,
        first: if scope[0] { ga.unwrap_or(a) } else { a }.into(),
        second: if scope[1] { gb.unwrap_or(b) } else { b }.into(),
        boundary,
        start_x: at.x,
        start_offset: editor.session.viewport.offset.x,
        rtl,
        original,
        value: original,
    };
    editor.field = None;
    true
}

/// Follow the pointer at design `x` in the current view with the kerning value of the drag.
pub(in super::super) fn move_kern(editor: &mut EditorWidget, x: f64) -> Option<EditorEvent> {
    let viewport = editor.session.viewport.clone();
    let Drag::Kern {
        boundary,
        start_x,
        start_offset,
        rtl,
        original,
        value,
        ..
    } = &mut editor.drag
    else {
        return None;
    };
    // The same pointer in the view of the press: the anchored view moves under the pointer.
    let x = x + (viewport.offset.x - *start_offset) / viewport.zoom;
    let previous = *value;
    let step = runebender::outline::point_ops::DOT_GRID_SPACING;
    *value = runebender::text::buffer::TextBuffer::manual_kerning_value(
        *original, *start_x, x, *rtl, step,
    );
    if *value == previous {
        return None;
    }
    let gap = Some((*boundary, *value - *original));
    // With live layout tables, at a master and between masters, the line is shaped with the
    // dragged value through the same layout as the commit. A line without them, which no
    // build has given tables, moves the pair after shaping.
    if editor.text.as_ref()?.has_live_layout() {
        editor.follow_gesture();
    } else {
        editor.text.as_mut()?.buffer.preview_drag_gap(gap);
    }
    Some(EditorEvent::PreviewKern(gap))
}

pub(in super::super) fn finish_kern(
    editor: &mut EditorWidget,
    cancelled: bool,
) -> Option<EditorEvent> {
    let Drag::Kern {
        first,
        second,
        original,
        value,
        ..
    } = std::mem::replace(&mut editor.drag, Drag::None)
    else {
        return None;
    };
    if (cancelled || value == original)
        && let Some(text) = &mut editor.text
    {
        text.buffer.preview_drag_gap(None);
    }
    editor.end_gesture(cancelled || value == original);
    Some(if !cancelled && value != original {
        EditorEvent::KernPair(first, second, value)
    } else {
        EditorEvent::PreviewKern(None)
    })
}

/// Place the caret at a press of the text tool, and make the sort under it the glyph being
/// edited.
pub(in super::super) fn press(editor: &mut EditorWidget, ctx: &mut EventCtx<'_>, at: Point) {
    let Some(text) = editor.text.as_mut() else {
        return;
    };
    editor.cursor_blink_elapsed_ns = 0;
    editor.cursor_visible = true;
    ctx.request_anim_frame();
    let design = editor.session.viewport.screen_to_design(at);
    if let Some((index, cluster_glyph)) = text.click(design)
        && let Some(glyph) = text.activate(index, cluster_glyph)
    {
        ctx.submit_action::<EditorEvent>(EditorEvent::EditGlyph {
            name: glyph,
            tool: Tool::Text,
        });
    }
    editor.emit_text_proof_selection(ctx);
    ctx.request_render();
}

/// Handle IME composition and paste, and restart the caret blink.
/// Returns true when the event was consumed.
pub(in super::super) fn input(
    editor: &mut EditorWidget,
    ctx: &mut EventCtx<'_>,
    event: &TextEvent,
) -> bool {
    if editor.tool == Tool::Text && editor.text.is_some() {
        editor.cursor_blink_elapsed_ns = 0;
        editor.cursor_visible = true;
        ctx.request_anim_frame();
    }
    if editor.tool == Tool::Text
        && let Some(text) = editor.text.as_mut()
        && let TextEvent::Ime(ime) = event
    {
        let changed = match ime {
            masonry::core::Ime::Preedit(value, _) => {
                text.set_preedit(value.clone());
                false
            }
            masonry::core::Ime::Commit(value) => text.commit_preedit(value),
            masonry::core::Ime::Disabled => {
                text.set_preedit(String::new());
                false
            }
            masonry::core::Ime::Enabled => false,
        };
        if changed {
            editor.emit_text_changed(ctx);
        }
        // Composition can change the visible run even when the commit
        // contains no glyph the document can place. Refit after every
        // IME transition so cancelling or rejecting a preedit cannot
        // leave the viewport sized for stale composition text.
        editor.fit_text();
        ctx.request_render();
        ctx.set_handled();
        return true;
    }
    if editor.tool == Tool::Text
        && let Some(text) = editor.text.as_mut()
        && let TextEvent::ClipboardPaste(value) = event
    {
        if text.commit_preedit(value) {
            editor.fit_text();
            ctx.request_render();
            editor.emit_text_changed(ctx);
        }
        ctx.set_handled();
        return true;
    }
    false
}

/// Handle Command-C, Command-X and Command-A in the text line.
/// Returns true when the key was consumed.
pub(in super::super) fn command_key(
    editor: &mut EditorWidget,
    ctx: &mut EventCtx<'_>,
    key: &KeyboardEvent,
    cmd: bool,
) -> bool {
    if editor.tool == Tool::Text
        && let Some(text) = editor.text.as_mut()
        && cmd
        && let Key::Character(character) = &key.key
    {
        if character.eq_ignore_ascii_case("c") || character.eq_ignore_ascii_case("x") {
            if let Some(selected) = text.buffer.selected_text().filter(|text| !text.is_empty()) {
                ctx.set_clipboard(selected);
                if character.eq_ignore_ascii_case("x") {
                    text.buffer.delete_after_cursor();
                    text.buffer.shape_arabic_if_rtl();
                    editor.fit_text();
                    ctx.request_render();
                    editor.emit_text_changed(ctx);
                }
            }
            ctx.set_handled();
            return true;
        }
        if character.eq_ignore_ascii_case("a") {
            text.buffer.select_range(0, text.buffer.len());
            editor.emit_text_proof_selection(ctx);
            ctx.request_render();
            ctx.set_handled();
            return true;
        }
    }
    false
}

/// Adjust sidebearings or kerning right in the text line without leaving `Tool::Text`.
///
/// Matches Glyphs/Counterpunch spacing ergonomics:
/// - `Alt+ArrowLeft/Right` = kerning ±1u (`+Shift` = 10u, `+Ctrl` = 10u, `+Ctrl+Shift` = 100u).
/// - `Alt+ArrowDown` = split a group-kerned pair at the caret into a glyph exception.
/// - `Alt+Backspace/Delete` = delete the active pair (drops an exception back to its group).
/// - `Ctrl+ArrowLeft/Right` = nudge LSB ±1u (`+Shift` = 10u).
/// - `Cmd+ArrowLeft/Right` = nudge RSB ±1u (`+Shift` = 10u).
pub(in super::super) fn kern_key(
    editor: &mut EditorWidget,
    ctx: &mut EventCtx<'_>,
    key: &KeyboardEvent,
) -> bool {
    if editor.tool != Tool::Text || editor.field.is_some() {
        return false;
    }
    let alt = key.modifiers.alt();
    let ctrl = key.modifiers.ctrl();
    let meta = key.modifiers.meta();
    let shift = key.modifiers.shift();

    // Sidebearing nudges directly in the text line (Ctrl+Arrow = LSB, Cmd+Arrow = RSB).
    if !alt && (ctrl ^ meta) {
        let dir = match &key.key {
            Key::Named(NamedKey::ArrowLeft) => -1.0,
            Key::Named(NamedKey::ArrowRight) => 1.0,
            _ => return false,
        };
        let step = if shift { 10.0 } else { 1.0 };
        ctx.submit_action::<EditorEvent>(EditorEvent::NudgeSidebearing {
            left: ctrl,
            delta: dir * step,
        });
        ctx.request_render();
        ctx.set_handled();
        return true;
    }

    if !alt || meta {
        return false;
    }
    let Some(text) = editor.text.as_ref() else {
        return false;
    };
    let cursor = text.buffer.cursor();
    let Some((a, b, _, rtl, original)) = text
        .buffer
        .drag_pair(cursor)
        .or_else(|| text.buffer.drag_pair(cursor.saturating_add(1)))
    else {
        return false;
    };
    let scope = text.buffer.kern_scope(a, b);
    let [ga, gb] = text.buffer.pair_groups(a, b);
    let first = if scope[0] { ga.unwrap_or(a) } else { a }.to_owned();
    let second = if scope[1] { gb.unwrap_or(b) } else { b }.to_owned();

    match &key.key {
        Key::Named(NamedKey::ArrowLeft) | Key::Named(NamedKey::ArrowRight) => {
            let dir = if matches!(key.key, Key::Named(NamedKey::ArrowLeft)) {
                -1.0
            } else {
                1.0
            };
            let base_step = if ctrl { 10.0 } else { 1.0 };
            let step = if shift { base_step * 10.0 } else { base_step };
            let delta = if rtl { -dir * step } else { dir * step };
            ctx.submit_action::<EditorEvent>(EditorEvent::KernPair(
                first,
                second,
                original + delta,
            ));
            ctx.request_render();
            ctx.set_handled();
            true
        }
        Key::Named(NamedKey::ArrowDown) => {
            if (ga.is_some() && scope[0]) || (gb.is_some() && scope[1]) {
                ctx.submit_action::<EditorEvent>(EditorEvent::KernPair(
                    a.to_owned(),
                    b.to_owned(),
                    original,
                ));
                ctx.request_render();
                ctx.set_handled();
                true
            } else {
                false
            }
        }
        Key::Named(NamedKey::Backspace | NamedKey::Delete) => {
            ctx.submit_action::<EditorEvent>(EditorEvent::RemoveKernPair(first, second));
            ctx.request_render();
            ctx.set_handled();
            true
        }
        _ => false,
    }
}

/// Type into the text line.
/// Returns true for every key without Command while the text tool holds a composition.
pub(in super::super) fn typing_key(
    editor: &mut EditorWidget,
    ctx: &mut EventCtx<'_>,
    key: &KeyboardEvent,
    cmd: bool,
    shift: bool,
) -> bool {
    // The text tool types. Everything a key would otherwise do to
    // the outline is off while it is in hand, because a person
    // typing "n" means the letter, not the pen.
    if editor.tool == Tool::Text
        && let Some(text) = editor.text.as_mut()
        && !cmd
    {
        let (handled, changed_text) = match &key.key {
            // Masonry, GPUI, and Web all deliver ordinary typing as a
            // logical character key. IME commits remain a separate path
            // for composed text.
            Key::Character(value) => {
                let value: String = value.chars().filter(|c| !c.is_control()).collect();
                let changed = !value.is_empty() && text.commit_preedit(&value);
                (true, changed)
            }
            Key::Named(NamedKey::Backspace) => {
                let changed = text.buffer.delete_before_cursor().is_some();
                if changed {
                    text.buffer.shape_arabic_if_rtl();
                }
                (changed, changed)
            }
            Key::Named(NamedKey::Delete) => {
                let changed = text.buffer.delete_after_cursor().is_some();
                if changed {
                    text.buffer.shape_arabic_if_rtl();
                }
                (changed, changed)
            }
            Key::Named(NamedKey::Enter) => {
                text.buffer.insert_line_break();
                (true, true)
            }
            Key::Named(arrow @ (NamedKey::ArrowLeft | NamedKey::ArrowRight))
                if text.buffer.is_vertical() =>
            {
                let delta = if *arrow == NamedKey::ArrowLeft { 1 } else { -1 };
                if shift {
                    text.buffer
                        .extend_selection_vertically(delta, text.line_height);
                } else {
                    text.buffer.move_cursor_vertically(delta, text.line_height);
                }
                (true, false)
            }
            Key::Named(NamedKey::ArrowUp) if text.buffer.is_vertical() => {
                if shift {
                    text.buffer.extend_selection_visual_left();
                } else {
                    text.buffer.move_cursor_visual_left();
                }
                (true, false)
            }
            Key::Named(NamedKey::ArrowDown) if text.buffer.is_vertical() => {
                if shift {
                    text.buffer.extend_selection_visual_right();
                } else {
                    text.buffer.move_cursor_visual_right();
                }
                (true, false)
            }
            Key::Named(NamedKey::ArrowLeft) => {
                if shift {
                    text.buffer.extend_selection_visual_left();
                } else {
                    text.buffer.move_cursor_visual_left();
                }
                (true, false)
            }
            Key::Named(NamedKey::ArrowRight) => {
                if shift {
                    text.buffer.extend_selection_visual_right();
                } else {
                    text.buffer.move_cursor_visual_right();
                }
                (true, false)
            }
            Key::Named(NamedKey::ArrowUp) => {
                if shift {
                    text.buffer
                        .extend_selection_vertically(-1, text.line_height);
                } else {
                    text.buffer.move_cursor_vertically(-1, text.line_height);
                }
                (true, false)
            }
            Key::Named(NamedKey::ArrowDown) => {
                if shift {
                    text.buffer.extend_selection_vertically(1, text.line_height);
                } else {
                    text.buffer.move_cursor_vertically(1, text.line_height);
                }
                (true, false)
            }
            Key::Named(NamedKey::Home) => {
                if shift {
                    text.buffer.extend_selection_to_line_edge(false);
                } else {
                    text.buffer.move_cursor_to_line_edge(false);
                }
                (true, false)
            }
            Key::Named(NamedKey::End) => {
                if shift {
                    text.buffer.extend_selection_to_line_edge(true);
                } else {
                    text.buffer.move_cursor_to_line_edge(true);
                }
                (true, false)
            }
            _ => (false, false),
        };
        if handled {
            // A longer line needs more room; refit only while the
            // caret is at the end, so it does not fight a person who
            // has zoomed in on a pair.
            let at_end = text.buffer.cursor() == text.buffer.len();
            if at_end {
                editor.fit_text();
            }
            if changed_text {
                editor.emit_text_changed(ctx);
            } else {
                editor.emit_text_proof_selection(ctx);
            }
            ctx.request_render();
            ctx.set_handled();
        }
        return true;
    }
    false
}
