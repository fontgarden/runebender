// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Menu and parameterized command metadata shared by the palette, help and live tools.

use super::AppAction;
use super::palette::Context;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Entry {
    pub menu: &'static str,
    pub title: &'static str,
    pub accelerator: Option<&'static str>,
    pub action: AppAction,
}

impl Entry {
    pub(crate) fn group(self) -> &'static str {
        if self.menu.is_empty() {
            "Tools"
        } else {
            self.menu
        }
    }

    pub(crate) fn label(self) -> String {
        if self.menu.is_empty() {
            self.title.to_owned()
        } else {
            format!("{} · {}", self.menu, self.title)
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Open,
    Proof,
    Width,
    Left,
    Right,
    Move,
    X,
    Y,
}

pub(crate) struct Spec {
    pub kind: Kind,
    pub prefixes: &'static [&'static str],
    pub syntax: &'static str,
    pub example: &'static str,
    pub help: &'static str,
}

impl Spec {
    pub(crate) fn unavailable(&self, context: &Context) -> Option<&'static str> {
        use Kind as K;
        if context.names.is_none() {
            return Some("Open a font first");
        }
        if matches!(self.kind, K::Open | K::Proof) {
            return None;
        }
        let Some(editor) = &context.editor else {
            return Some("Open a glyph on an editable master first");
        };
        match self.kind {
            K::Move if !editor.selected => Some("Select points, anchors or a component first"),
            K::X | K::Y if editor.reference.is_none() => Some("Select outline points first"),
            K::Left | K::Right if editor.ink.is_none() => {
                Some("Sidebearings need a glyph with ink")
            }
            _ => None,
        }
    }
}

pub(crate) const SPECS: &[Spec] = &[
    Spec {
        kind: Kind::Open,
        prefixes: &["open glyph"],
        syntax: "Open glyph <name>",
        example: "Open glyph A",
        help: "Open a tab by exact glyph name and case.",
    },
    Spec {
        kind: Kind::Proof,
        prefixes: &["show proof", "proof"],
        syntax: "Show proof <text>",
        example: "Show proof HHOHOOH",
        help: "Open a custom Text proof of up to 4096 characters.",
    },
    Spec {
        kind: Kind::Width,
        prefixes: &["set advance width", "set width", "advance width", "width"],
        syntax: "Width <units>",
        example: "Set advance width 560",
        help: "Set the nonnegative advance width.",
    },
    Spec {
        kind: Kind::Left,
        prefixes: &["set left sidebearing", "left sidebearing", "set lsb", "lsb"],
        syntax: "LSB <units>",
        example: "Set left sidebearing 60",
        help: "Shift the ink and keep the advance fixed.",
    },
    Spec {
        kind: Kind::Right,
        prefixes: &[
            "set right sidebearing",
            "right sidebearing",
            "set rsb",
            "rsb",
        ],
        syntax: "RSB <units>",
        example: "Set right sidebearing 40",
        help: "Change the advance and keep the ink fixed.",
    },
    Spec {
        kind: Kind::Move,
        prefixes: &["move selection", "move"],
        syntax: "Move <dx> <dy>",
        example: "Move 12 -4",
        help: "Move the selection in font units. Positive Y is up.",
    },
    Spec {
        kind: Kind::Move,
        prefixes: &["move selection", "move"],
        syntax: "Move <left|right|up|down> <units>",
        example: "Move selection right 12",
        help: "Move selected points, anchors or a component.",
    },
    Spec {
        kind: Kind::X,
        prefixes: &["set x", "x"],
        syntax: "X <units>",
        example: "Set X 120",
        help: "Set X at the current Coordinates reference.",
    },
    Spec {
        kind: Kind::Y,
        prefixes: &["set y", "y"],
        syntax: "Y <units>",
        example: "Set Y 700",
        help: "Set Y at the current Coordinates reference.",
    },
];

pub(crate) const OPEN_KEY: &str = "k";
pub(crate) const ALTERNATE_KEY: &str = "p";

#[cfg(target_arch = "wasm32")]
pub(crate) static USE_SUPER: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

pub(crate) fn apple_shortcuts() -> bool {
    #[cfg(target_arch = "wasm32")]
    return USE_SUPER.get().copied().unwrap_or(false);
    #[cfg(not(target_arch = "wasm32"))]
    cfg!(target_os = "macos")
}

pub(crate) fn palette_shortcut() -> &'static str {
    if apple_shortcuts() {
        "Meta+K"
    } else {
        "Control+K"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::command::palette::{Editor, Operation};

    #[test]
    fn registry_examples_parse_and_use_the_advertised_operation() {
        let context = Context {
            names: Some(std::sync::Arc::new([("A".to_owned(), 0)].into())),
            editor: Some(Editor {
                width: 500.,
                ink: Some((20., 450.)),
                selected: true,
                reference: Some((0., 0.)),
            }),
            ..Context::default()
        };
        for spec in SPECS {
            let (operation, _) = context.parse(spec.example).unwrap().unwrap();
            let kind = match operation {
                Operation::Open(_) => Kind::Open,
                Operation::Proof(_) => Kind::Proof,
                Operation::Width(_) => Kind::Width,
                Operation::Left(_) => Kind::Left,
                Operation::Right(_) => Kind::Right,
                Operation::Move(_, _) => Kind::Move,
                Operation::X(_) => Kind::X,
                Operation::Y(_) => Kind::Y,
            };
            assert!(kind == spec.kind, "{}", spec.example);
            assert!(spec.unavailable(&Context::default()).is_some());
            for prefix in spec.prefixes {
                assert!(
                    context.parse(prefix).unwrap().is_err(),
                    "{prefix} needs arguments"
                );
            }
        }
    }
}
