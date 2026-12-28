// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `AppAction`: the workspace-level actions that a shortcut or a menu item can fire.
//!
//! The action table in `menus.rs` binds keys and menu positions to these values.
//! The type is in its own module below `widgets`, because the shortcut and menu widgets name it.

pub(crate) mod choices;
pub(crate) mod palette;
pub(crate) mod registry;

use self::choices::Tool;

/// Workspace-level actions a shortcut or a menu item can fire.
// Some variants are only constructed by the menu table, which the
// native menu bar reads, and that exists on macOS.
#[cfg_attr(
    not(target_os = "macos"),
    allow(
        dead_code,
        reason = "the menu table is read by the native menu bar, which is macOS only"
    )
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AppAction {
    Quit,
    OpenFont,
    OpenFontFolder,
    SaveAs,
    RevertToSaved,
    ExportFont,
    /// Install Runebender's live MCP configuration, Antigravity plugin, and bundled skills.
    ConnectAiClients,
    #[cfg(target_arch = "wasm32")]
    ExportWoff2,
    #[cfg(target_arch = "wasm32")]
    DownloadSources,
    Save,
    Undo,
    Redo,
    Overview,
    FontInfo,
    Tool(Tool),
    /// Hold Space to pan in a chrome-free filled preview.
    BeginSpacePan,
    /// Restore the selected tool and editing chrome when Space is released.
    EndSpacePan,
    FlipHorizontal,
    FlipVertical,
    Rotate90,
    RotateRight,
    Rotate180,
    RemoveOverlap,
    BooleanUnion,
    BooleanSubtract,
    BooleanIntersect,
    BooleanExclude,
    Decompose,
    Duplicate,
    DuplicateRepeat,
    ReverseContours,
    SetStartPoint,
    TidyPaths,
    AddExtremes,
    RoundCoordinates,
    CorrectPathDirection,
    HyperToCubic,
    MetaballsToCubic,
    MetaballsToHyperbezier,
    FontMetaballsToCubic,
    QuadsToCubics,
    CubicsToQuads,
    RoundCorners,
    Harmonize,
    Balance,
    Optimize,
    FilterOffset,
    FilterExtrude,
    FilterRoughen,
    FilterSlant,
    Copy,
    Paste,
    CopySelectedGlyphs,
    SelectAll,
    DeselectAll,
    InvertSelection,
    NewFont,
    /// Switch the active design standard (`font-garden` or `google-fonts`).
    Standard(&'static str),
    CycleTheme,
    Theme(&'static str),
    /// Flip the native window blur the current theme asks for, without restarting.
    ToggleTranslucency,
    CommandPalette,
    ZoomToFit,
    ShowAllMasters,
    NextMaster,
    PreviousMaster,
    SelectMaster(usize),
    NextSampleString,
    PreviousSampleString,
    /// Show the open glyph in each joining context, in the Proof section and the reading proof.
    JoiningContexts,
    /// Go to the next glyph with the purple mark, a draft the designer has not graded.
    NextDraft,
    PreviousDraft,
    /// Give the open glyph a grade, then go to the next draft.
    GradeRed,
    GradeOrange,
    GradeYellow,
    GradeGreen,
    /// Apply the glyph in the active proposal review.
    AcceptReviewProposal,
    /// Discard the active proposal.
    RejectReviewProposal,
    /// Open the next glyph and proposal awaiting review.
    NextReviewProposal,
    GridDots,
    GridLines,
    MeasureColorize,
    MeasureHandles,
    MeasureSegments,
    MeasureSizes,
    MeasureSpans,
    MeasureSideBearings,
    MeasurePopcount,
    MeasureAllOn,
    MeasureAllOff,
    /// The Graph menu: the canvas, a new file, save it, run it.
    GraphTab,
    GraphNew,
    GraphOpen,
    GraphSave,
    GraphRun,
    /// Add every glyph the selected coverage filter is missing.
    GenerateMissing,
    NewGlyph,
    DuplicateGlyph,
    RemoveGlyph,
    UpdateMetrics,
    Reinterpolate,
    CheckJoining,
    ComposeFromAnchors,
    BakeMasks,
    ExportGlyphSvg,
    TraceImage,
    TraceImageSmooth,
    TraceImageSmoothG2,
    TraceImageLine,
    BoldenWithModel,
    PlaceImage,
    ImportSvg,
    RemoveImage,
    /// The grid's order in the View menu.
    SortByName,
    SortByUnicode,
}

impl AppAction {
    /// Whether this command belongs to the experimental Graph view.
    pub(crate) fn requires_graph_view(self) -> bool {
        matches!(
            self,
            Self::GraphTab | Self::GraphNew | Self::GraphOpen | Self::GraphSave | Self::GraphRun
        )
    }
}
