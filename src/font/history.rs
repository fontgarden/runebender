// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Direction and results shared by canonical document transactions.

/// Direction for replaying canonical document history.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryDirection {
    /// Restore the state before the most recent edit.
    Undo,
    /// Restore the state after the most recently undone edit.
    Redo,
}

/// Result of a canonical history replay request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryReplayOutcome {
    /// The selected glyph layer had no step in the requested direction.
    Empty,
    /// The selected glyph layer replayed one step.
    Applied,
}

/// Why canonical history replay did not apply a step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HistoryReplayError<E> {
    /// The live layer no longer matches the state expected by this step.
    Stale,
    /// The document rejected the replacement without changing its state.
    Apply(E),
}

impl<E: std::fmt::Display> std::fmt::Display for HistoryReplayError<E> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Stale => formatter.write_str("history step is stale"),
            Self::Apply(error) => write!(formatter, "history replay failed: {error}"),
        }
    }
}

impl<E: std::error::Error + 'static> std::error::Error for HistoryReplayError<E> {}
