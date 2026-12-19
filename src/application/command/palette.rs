// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Typed commands share one grammar between search, preview, and dispatch.

use std::{collections::HashMap, sync::Arc};

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Operation {
    Open(String),
    Proof(String),
    Width(f64),
    Left(f64),
    Right(f64),
    Move(f64, f64),
    X(f64),
    Y(f64),
}

#[derive(Clone, Debug)]
pub(crate) struct Target {
    pub revision: u64,
    pub master: usize,
    pub glyph: String,
    pub names: std::sync::Weak<HashMap<String, usize>>,
}

#[derive(Default)]
pub(crate) struct Context {
    pub target: Option<Target>,
    pub names: Option<Arc<HashMap<String, usize>>>,
    pub summary: String,
    pub editor: Option<Editor>,
}

pub(crate) struct Editor {
    pub width: f64,
    pub ink: Option<(f64, f64)>,
    pub selected: bool,
    pub reference: Option<(f64, f64)>,
}

fn units(s: &str) -> Option<f64> {
    s.parse::<f64>().ok().filter(|v| v.abs() <= 1_000_000.)
}

impl Context {
    /// Reserve recognized argument forms even on errors.
    /// A malformed edit must never fall through to fuzzy menu execution.
    pub(crate) fn parse(&self, query: &str) -> Option<Result<(Operation, String), &'static str>> {
        use super::registry::{Kind as K, SPECS};
        let text = query.trim();
        let lower = text.to_ascii_lowercase();
        let (spec, prefix) = SPECS.iter().find_map(|spec| {
            spec.prefixes
                .iter()
                .find(|prefix| {
                    lower.strip_prefix(**prefix).is_some_and(|suffix| {
                        suffix.is_empty() || suffix.starts_with(char::is_whitespace)
                    })
                })
                .map(|prefix| (spec, prefix))
        })?;
        if let Some(reason) = spec.unavailable(self) {
            return Some(Err(reason));
        }
        let arg = text[prefix.len()..].trim();
        if arg.is_empty() {
            return Some(Err(spec.example));
        }
        let kind = spec.kind;
        if kind == K::Open {
            return Some(if self.names.as_ref()?.contains_key(arg) {
                Ok((Operation::Open(arg.into()), format!("Open glyph · {arg}")))
            } else {
                Err("Unknown glyph · use its exact name and case")
            });
        }
        if kind == K::Proof {
            return Some(if arg.chars().count() <= 4096 {
                Ok((Operation::Proof(arg.into()), format!("Show proof · {arg}")))
            } else {
                Err("Proof text exceeds 4096 characters")
            });
        }
        let editor = self.editor.as_ref()?;
        let words: Vec<_> = lower[prefix.len()..].split_whitespace().collect();
        let values = words.as_slice();
        if kind == K::Move {
            let delta = match values {
                [a, b] => units(b).and_then(|v| match *a {
                    "right" => Some((v, 0.)),
                    "left" => Some((-v, 0.)),
                    "up" => Some((0., v)),
                    "down" => Some((0., -v)),
                    _ => Some((units(a)?, v)),
                }),
                _ => None,
            };
            return Some(match delta {
                Some((x, y)) if x != 0. || y != 0. => Ok((
                    Operation::Move(x, y),
                    format!("Move selection · X by {x}   Y by {y}"),
                )),
                _ => Err("Try Move 12 -4 or Move selection up 10"),
            });
        }
        let [value] = values else {
            return Some(Err("Enter one value in font units"));
        };
        let Some(v) = units(value) else {
            return Some(Err("Enter a number within ±1,000,000 units"));
        };
        if matches!(kind, K::X | K::Y) {
            let Some((x, y)) = editor.reference else {
                return Some(Err("Select outline points first"));
            };
            return Some(Ok(if kind == K::X {
                (
                    Operation::X(v),
                    format!("Selection reference · X {x:.2} to {v}"),
                )
            } else {
                (
                    Operation::Y(v),
                    format!("Selection reference · Y {y:.2} to {v}"),
                )
            }));
        }
        if kind == K::Width {
            return Some(if v < 0. {
                Err("Advance width cannot be negative")
            } else {
                Ok((
                    Operation::Width(v),
                    format!("Advance width · {} to {v}", editor.width),
                ))
            });
        }
        let Some((left, right)) = editor.ink else {
            return Some(Err("Sidebearings need a glyph with ink"));
        };
        Some(if kind == K::Left {
            Ok((
                Operation::Left(v),
                format!("Left sidebearing · {left:.2} to {v} · keep width"),
            ))
        } else if right + v < 0. {
            Err("This would make the advance negative")
        } else {
            Ok((
                Operation::Right(v),
                format!(
                    "Right sidebearing · {:.2} to {v} · keep left",
                    editor.width - right
                ),
            ))
        })
    }
}
