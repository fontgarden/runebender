// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Launch options: the `RUNEBENDER_*` environment variables of the editor, parsed once.
//!
//! [`LaunchOptions::from_env`] is the only place where the editor reads these variables.
//! The rest of the application reads the typed fields of [`LaunchOptions::current`].
//! [`VARIABLES`] names each variable with its help text, and a test compares that table with the
//! table in `docs/UI-DESIGN.md`.

use crate::application::command::choices::{PreviewView, Rail, Tool, ViewOptions};
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::OnceLock;

/// One environment variable that the editor reads at launch.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "only the documentation test reads the value syntax and the help text"
    )
)]
pub(crate) struct Variable {
    /// The name of the variable.
    pub(crate) name: &'static str,
    /// The value syntax that the documentation shows after the name.
    pub(crate) value: &'static str,
    /// What the variable does, as one line of documentation.
    pub(crate) help: &'static str,
}

const fn variable(name: &'static str, value: &'static str, help: &'static str) -> Variable {
    Variable { name, value, help }
}

/// Every variable that [`LaunchOptions`] holds, in the order of the documentation.
pub(crate) const VARIABLES: &[Variable] = &[
    variable(
        "RUNEBENDER_SCREENSHOT",
        "<path>",
        "Render one frame to this PNG file and exit without a window.",
    ),
    variable(
        "RUNEBENDER_PANEL_LAYOUT",
        "1",
        "In a capture, write the measured commands, text fields and choices to a sibling JSON file.",
    ),
    variable(
        "RUNEBENDER_COMMAND_LAYOUT",
        "1",
        "Older spelling of RUNEBENDER_PANEL_LAYOUT.",
    ),
    variable(
        "RUNEBENDER_SIZE",
        "1100x720",
        "Logical size of the capture; the default is 1100 by 720.",
    ),
    variable(
        "RUNEBENDER_SCALE",
        "2",
        "Device-pixel scale of the capture at the same logical layout.",
    ),
    variable(
        "RUNEBENDER_GLYPH",
        "<name>",
        "Open this glyph in the editor.",
    ),
    variable(
        "RUNEBENDER_OPEN",
        "<name>",
        "Create the workspace with the editor already on this glyph, without the steps of opening it.",
    ),
    variable(
        "RUNEBENDER_SELECTED",
        "<name>",
        "In a capture, select this glyph in the grid.",
    ),
    variable(
        "RUNEBENDER_SELECTALL",
        "1",
        "Select all points in the open glyph.",
    ),
    variable(
        "RUNEBENDER_EXPAND",
        "<key>[,<key>]",
        "In a capture, expand the panel sections with these collapse keys.",
    ),
    variable(
        "RUNEBENDER_COLLAPSED",
        "<key,...>",
        "Collapse these panel sections.",
    ),
    variable(
        "RUNEBENDER_HIDDEN_DOCKS",
        "<left,right>",
        "Fold these docks away, as the footer toggles do.",
    ),
    variable(
        "RUNEBENDER_CAT",
        "<Number|Symbol|Mark>",
        "Select this category in the sidebar and expand the Categories section.",
    ),
    variable(
        "RUNEBENDER_SCRIPT",
        "<label>",
        "Select this script group in the sidebar and open its coverage rows.",
    ),
    variable(
        "RUNEBENDER_VIEW_MODE",
        "list",
        "Show the overview as a list.",
    ),
    variable(
        "RUNEBENDER_EXPORT",
        "1",
        "Open the native Export Font inspector.",
    ),
    variable(
        "RUNEBENDER_RAIL",
        "<ai|chat|scripts|shapes>",
        "Open this tool pane.",
    ),
    variable(
        "RUNEBENDER_TOOL",
        "<interpolation|hand|metaball|measure|label|text|sketch|shapes>",
        "Start with this tool instead of the selection tool.",
    ),
    variable(
        "RUNEBENDER_VIEW",
        "<option,...>",
        "Override the default comb, stroke width and continuity overlays with a list of canvas options: `comb`, `stroke_width` (or `thickness`), `ink_thickness`, `continuity`, `colorize`, `handles`, `segments`, `bearings`, `popcount`, `components`.",
    ),
    variable(
        "RUNEBENDER_THICKNESS_REFERENCE",
        "<units>",
        "Override the master reference width in font units for both heatmaps.",
    ),
    variable(
        "RUNEBENDER_COMPONENT",
        "<n>",
        "Open the open glyph's component at index `n` in place, inside its composite.",
    ),
    variable(
        "RUNEBENDER_AXIS",
        "wght=500,wdth=80",
        "Set the design-space location.",
    ),
    variable(
        "RUNEBENDER_MASTER",
        "<name>",
        "Make this master active, by its style name.",
    ),
    variable(
        "RUNEBENDER_SHOW_LAYERS",
        "1",
        "Turn on the eye of every layer of the open glyph.",
    ),
    variable(
        "RUNEBENDER_LAYER",
        "<name>",
        "Edit this layer of the open glyph, by its name in the Layers panel.",
    ),
    variable("RUNEBENDER_BACKGROUND", "0", "Hide the background layers."),
    variable(
        "RUNEBENDER_MARK_CLOUD",
        "1",
        "Show the mark cloud and expand the Background section.",
    ),
    variable(
        "RUNEBENDER_REFERENCE",
        "<name>",
        "Fill the Reference field with this glyph name.",
    ),
    variable(
        "RUNEBENDER_TEXT",
        "<text>",
        "Start a text session in the editor with this text.",
    ),
    variable(
        "RUNEBENDER_TEXT_FEATURES_DISABLED",
        "<tag,...>",
        "Turn off these OpenType features in the text session.",
    ),
    variable(
        "RUNEBENDER_TEXT_SCRIPT",
        "<tag>",
        "Shape the text session with this OpenType script tag.",
    ),
    variable(
        "RUNEBENDER_TEXT_LANGUAGE",
        "<tag>",
        "Shape the text session with this OpenType language tag.",
    ),
    variable(
        "RUNEBENDER_TEXT_SELECTION",
        "<start>:<end>",
        "Select this range of the text session.",
    ),
    variable(
        "RUNEBENDER_PREVIEW_TEXT",
        "<text>",
        "Set the text of the proof strip.",
    ),
    variable(
        "RUNEBENDER_PREVIEW_BLUR",
        "<radius>",
        "Blur the proof strip by this radius, from 0 to 8.",
    ),
    variable("RUNEBENDER_PREVIEW_INVERT", "1", "Invert the proof strip."),
    variable(
        "RUNEBENDER_PREVIEW",
        "<pieces|model>",
        "In a capture, show this view of the proof strip; `model` waits for the first drawing of the trained font.",
    ),
    variable(
        "RUNEBENDER_NEURAL_STATUS",
        "<text>",
        "In a capture, show this training status in the Neural section.",
    ),
    variable(
        "RUNEBENDER_PROOF_VIEW",
        "<1|toggle|before|waterfall|text>",
        "Open the proof view: `1` opens Compare, `toggle` and `before` open Toggle on the right-hand or left-hand revision, `waterfall` and `text` open those pages.",
    ),
    variable(
        "RUNEBENDER_PROOF_DARK",
        "1",
        "Open the proof page in dark mode.",
    ),
    variable(
        "RUNEBENDER_PROOF_TEXT",
        "<text>",
        "Set a custom sample of at most 4096 characters for the reading proof.",
    ),
    variable(
        "RUNEBENDER_PROOF_MENU",
        "1",
        "Open the sample menu of the reading proof.",
    ),
    variable(
        "RUNEBENDER_PROOF_SAMPLE",
        "1",
        "With `RUNEBENDER_GLYPH`, create and select an in-memory sample proposal for the proof view.",
    ),
    variable(
        "RUNEBENDER_LABEL_SAMPLE",
        "<n>",
        "With `RUNEBENDER_GLYPH`, select this sample of the label tool.",
    ),
    variable(
        "RUNEBENDER_SCRIPT_DRAFT",
        "<code>",
        "Open a script draft with this content in the Scripts pane.",
    ),
    variable(
        "RUNEBENDER_SCRIPT_NAME",
        "<name>",
        "Name the script draft; the default is `headless-recipe.py`.",
    ),
    variable(
        "RUNEBENDER_SCRIPT_PARAMETERS",
        "<json>",
        "Set the parameters of the script draft.",
    ),
    variable(
        "RUNEBENDER_CHAT_SAMPLE",
        "<1|listening|detail|busy|models>",
        "Fill the Chat pane with a sample exchange; the named values show the open microphone, an open detail, a running tool or the model list.",
    ),
    variable(
        "RUNEBENDER_MODEL",
        "<dir>",
        "Load the outline model in this folder.",
    ),
    variable(
        "RUNEBENDER_PROPOSAL_PREVIEW",
        "<task>",
        "Show the review overlay of the proposal with this task name.",
    ),
    variable("RUNEBENDER_NODES", "<file>", "Open this graph file."),
    variable(
        "RUNEBENDER_NODES_CONTENT_FIXTURE",
        "1",
        "Open the fixed code-and-image graph layout that interface reviews use.",
    ),
    variable("RUNEBENDER_MODE", "graph", "Start in the Graph view."),
    variable(
        "RUNEBENDER_GRAPH_SCRIPT",
        "<index>",
        "In a capture of the Graph view, add a code node with this example script.",
    ),
    variable(
        "RUNEBENDER_GRAPH_EXPANDED",
        "1",
        "In a capture of the Graph view, show the first proof image expanded.",
    ),
    variable(
        "RUNEBENDER_IN_WINDOW_MENU",
        "1",
        "On macOS, show the in-window menu that the other platforms use.",
    ),
    variable(
        "RUNEBENDER_MENU_OPEN",
        "<title>",
        "Open the in-window menu with this title.",
    ),
    variable(
        "RUNEBENDER_FRAME_STATS",
        "1",
        "In a window, render every frame and report the frame cadence on stderr.",
    ),
    variable(
        "RUNEBENDER_FRAME_TIMES",
        "<1|path>",
        "In a window, record frame times without a change of pacing: `1` writes to stderr, a path replaces that file, and the footer shows the last second.",
    ),
    variable(
        "RUNEBENDER_SPECIMEN",
        "<path>",
        "Attach this raster specimen image at launch, as if dropped onto the Glyph Grid.",
    ),
    variable(
        "RUNEBENDER_SPECIMEN_STATE",
        "<ready|streaming|complete>",
        "In a capture with `RUNEBENDER_SPECIMEN`, set the specimen theater stage from the document's drawn glyphs.",
    ),
];

/// Where one headless capture goes and how large it is.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CaptureOptions {
    /// The PNG file to write.
    pub(crate) path: String,
    /// Write the rendered panel controls' geometry beside the PNG.
    pub(crate) panel_layout: bool,
    /// The logical size of the frame.
    pub(crate) size: (u32, u32),
    /// The device-pixel scale at that logical size.
    pub(crate) scale: f64,
}

/// The proof view that `RUNEBENDER_PROOF_VIEW` opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProofView {
    /// `1`: both revisions beside one another.
    Compare,
    /// `toggle`: one revision at a time, on the right-hand revision.
    Toggle,
    /// `before`: one revision at a time, on the left-hand revision.
    Before,
    /// `waterfall`: the sample at descending sizes.
    Waterfall,
    /// `text`: the reading proof.
    Text,
}

/// A script draft that the Scripts pane opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ScriptDraft {
    /// The file name of the draft.
    pub(crate) name: String,
    /// The code of the draft.
    pub(crate) content: String,
    /// The parameters of the draft, as JSON text.
    pub(crate) parameters: Option<String>,
}

/// The sample exchange that `RUNEBENDER_CHAT_SAMPLE` puts in the Chat pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChatSample {
    /// Any other value: the exchange with a prompt in the composer.
    Exchange,
    /// `listening`: the exchange, with the microphone shown open.
    Listening,
    /// `detail`: the exchange, with its detail open.
    Detail,
    /// `busy`: the exchange, with a tool running.
    Busy,
    /// `models`: the exchange, with the model list open.
    Models,
}

/// The specimen theater stage applied in a capture with `RUNEBENDER_SPECIMEN`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SpecimenCaptureState {
    /// `ready`: immediately after dropping the specimen sheet, before glyphs stream in.
    Ready,
    /// `streaming`: mid-stream with drawn glyphs highlighted as active waves.
    Streaming,
    /// `complete`: finished specimen build with all drawn glyphs complete.
    Complete,
}

/// Where the editor compiles a font for the proof strip and the reading proof.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CompileMode {
    /// On the calling thread, so the next frame shows the result: captures and unit tests.
    Blocking,
    /// On a worker thread, so the interface stays responsive: a window.
    Background,
}

/// The compile mode of this process, set once by the host.
static COMPILE_MODE: OnceLock<CompileMode> = OnceLock::new();

impl CompileMode {
    /// The compile mode of this process.
    ///
    /// When the host has not set one, a unit test build compiles on the calling thread, so a test
    /// sees the result at once, and other builds follow [`LaunchOptions::current`].
    pub(crate) fn current() -> Self {
        *COMPILE_MODE.get_or_init(|| {
            if cfg!(test) {
                Self::Blocking
            } else {
                LaunchOptions::current().compile_mode
            }
        })
    }

    /// Set the compile mode of this process before the first compile.
    ///
    /// Returns whether the mode took effect; a mode that is already set stays.
    pub(crate) fn set_current(mode: Self) -> bool {
        COMPILE_MODE.set(mode).is_ok()
    }
}

/// The values of the `RUNEBENDER_*` variables at launch.
pub(crate) struct LaunchOptions {
    /// Render one frame to a file and exit, instead of opening a window.
    pub(crate) capture: Option<CaptureOptions>,
    /// Render every frame of the window and report the cadence on stderr.
    pub(crate) frame_stats: bool,
    /// Record frame times to stderr for `1`, or to the file at this path.
    pub(crate) frame_times: Option<OsString>,
    /// Compile on the calling thread when `RUNEBENDER_SCREENSHOT` is set, even to a value that
    /// is not Unicode, and on a worker thread otherwise.
    pub(crate) compile_mode: CompileMode,
    /// The glyph that the editor opens at launch.
    pub(crate) glyph: Option<String>,
    /// Create a sample proposal for the open glyph, so the proof view has one to compare.
    #[cfg(unix)]
    pub(crate) proof_sample: bool,
    /// The index of the component of the open glyph to select and to open in place.
    pub(crate) component: Option<usize>,
    /// The sample of the label tool to select in the open glyph.
    pub(crate) label_sample: Option<usize>,
    /// Select all points of the open glyph.
    pub(crate) select_all: bool,
    /// The proof view to open.
    pub(crate) proof_view: Option<ProofView>,
    /// Show the proof page in dark mode.
    pub(crate) proof_dark: bool,
    /// The custom sample of the reading proof.
    pub(crate) proof_text: Option<String>,
    /// Open the sample menu of the reading proof.
    pub(crate) proof_menu: bool,
    /// The text of the proof strip.
    pub(crate) preview_text: Option<String>,
    /// In a capture, the glyph to select in the grid.
    pub(crate) selected: Option<String>,
    /// In a capture, the view of the proof strip.
    pub(crate) preview: Option<PreviewView>,
    /// In a capture, the training status of the Neural section.
    pub(crate) neural_status: Option<String>,
    /// In a capture, the collapse keys of the panel sections to expand.
    pub(crate) expand: Vec<String>,
    /// In a capture of the Graph view, the example script of a new code node.
    #[cfg(unix)]
    pub(crate) graph_script: Option<usize>,
    /// In a capture of the Graph view, show the first proof image expanded.
    #[cfg(unix)]
    pub(crate) graph_expanded: bool,
    /// The glyph that the workspace starts on in the editor, without the steps of opening it.
    pub(crate) open: Option<String>,
    /// The collapse keys of the panel sections to fold.
    pub(crate) collapsed: Vec<String>,
    /// The docks to fold away: `left`, `right` or both.
    pub(crate) hidden_docks: Vec<String>,
    /// The sidebar category to select.
    pub(crate) category: Option<String>,
    /// The index of the sidebar script group to select.
    pub(crate) script_group: Option<usize>,
    /// Show the overview as a list.
    pub(crate) list: bool,
    /// Open the native export inspector.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) export: bool,
    /// The tool pane to open.
    pub(crate) rail: Option<Rail>,
    /// The tool to start with.
    pub(crate) tool: Tool,
    /// The canvas view options to turn on.
    pub(crate) view: ViewOptions,
    /// The design-space location, as pairs of axis tag or name and value.
    pub(crate) axis: Vec<(String, f64)>,
    /// The style name of the master to make active.
    pub(crate) master: Option<String>,
    /// Turn on the eye of every layer of the open glyph.
    pub(crate) show_layers: bool,
    /// The name of the layer of the open glyph to edit.
    pub(crate) layer: Option<String>,
    /// Show the background layers.
    pub(crate) show_background: bool,
    /// Show the mark cloud.
    pub(crate) mark_cloud: bool,
    /// The text of the Reference field.
    pub(crate) reference: String,
    /// The text of the text session.
    pub(crate) text: String,
    /// The OpenType features to turn off in the text session.
    pub(crate) text_features_disabled: Vec<String>,
    /// The OpenType script tag of the text session.
    pub(crate) text_script: Option<String>,
    /// The OpenType language tag of the text session.
    pub(crate) text_language: Option<String>,
    /// The blur radius of the proof strip, from 0 to 8.
    pub(crate) preview_blur: f64,
    /// Invert the proof strip.
    pub(crate) preview_invert: bool,
    /// The script draft to open in the Scripts pane.
    pub(crate) script_draft: Option<ScriptDraft>,
    /// The sample exchange of the Chat pane.
    pub(crate) chat_sample: Option<ChatSample>,
    /// The folder of the outline model to load.
    pub(crate) model: Option<PathBuf>,
    /// The task name of the proposal whose review overlay to show.
    pub(crate) proposal_preview: Option<String>,
    /// The graph file to open.
    pub(crate) nodes: Option<PathBuf>,
    /// Start in the Graph view.
    pub(crate) graph_mode: bool,
    /// The range of the text session to select, as start and end offsets.
    pub(crate) text_selection: Option<(usize, usize)>,
    /// Open the fixed code-and-image graph layout that interface reviews use.
    pub(crate) nodes_content_fixture: bool,
    /// On macOS, show the in-window menu instead of the menu bar.
    pub(crate) in_window_menu: bool,
    /// The title of the in-window menu to open.
    pub(crate) menu_open: Option<String>,
    /// A raster specimen image to attach at launch, as if dropped onto the Glyph Grid.
    pub(crate) specimen: Option<PathBuf>,
    /// In a capture with `RUNEBENDER_SPECIMEN`, the specimen theater phase to present.
    pub(crate) specimen_state: Option<SpecimenCaptureState>,
}

/// A source of variable values: the process environment, or a table in a test.
struct Variables<'a>(&'a dyn Fn(&str) -> Option<OsString>);

impl Variables<'_> {
    /// The value as `std::env::var_os` returns it.
    fn os(&self, name: &str) -> Option<OsString> {
        debug_assert!(
            VARIABLES.iter().any(|variable| variable.name == name),
            "{name} has no row in VARIABLES"
        );
        (self.0)(name)
    }

    /// The value as `std::env::var` returns it: a value that is not Unicode counts as unset.
    fn text(&self, name: &str) -> Option<String> {
        self.os(name)?.into_string().ok()
    }

    /// Whether the variable is set to any value, Unicode or not.
    fn is_set(&self, name: &str) -> bool {
        self.os(name).is_some()
    }
}

impl LaunchOptions {
    /// The options of this process, read from the environment on the first call.
    pub(crate) fn current() -> &'static Self {
        static CURRENT: OnceLock<LaunchOptions> = OnceLock::new();
        CURRENT.get_or_init(Self::from_env)
    }

    /// Parse the options from the process environment.
    pub(crate) fn from_env() -> Self {
        Self::from_variables(&Variables(&|name| std::env::var_os(name)))
    }

    fn from_variables(variables: &Variables<'_>) -> Self {
        let capture = variables
            .text("RUNEBENDER_SCREENSHOT")
            .map(|path| CaptureOptions {
                path,
                panel_layout: variables
                    .text("RUNEBENDER_PANEL_LAYOUT")
                    .or(variables.text("RUNEBENDER_COMMAND_LAYOUT"))
                    .as_deref()
                    == Some("1"),
                size: variables
                    .text("RUNEBENDER_SIZE")
                    .and_then(|spec| {
                        let (width, height) = spec.split_once('x')?;
                        Some((width.trim().parse().ok()?, height.trim().parse().ok()?))
                    })
                    .unwrap_or((1100, 720)),
                scale: variables
                    .text("RUNEBENDER_SCALE")
                    .and_then(|value| value.parse::<f64>().ok())
                    .filter(|value| value.is_finite() && *value > 0.0)
                    .unwrap_or(1.0),
            });
        let synchronous_analysis = capture.is_some();
        Self {
            capture,
            frame_stats: variables.is_set("RUNEBENDER_FRAME_STATS"),
            frame_times: variables.os("RUNEBENDER_FRAME_TIMES"),
            compile_mode: if variables.is_set("RUNEBENDER_SCREENSHOT") {
                CompileMode::Blocking
            } else {
                CompileMode::Background
            },
            glyph: variables.text("RUNEBENDER_GLYPH"),
            #[cfg(unix)]
            proof_sample: variables.text("RUNEBENDER_PROOF_SAMPLE").as_deref() == Some("1"),
            component: variables
                .text("RUNEBENDER_COMPONENT")
                .and_then(|value| value.parse().ok()),
            label_sample: variables
                .text("RUNEBENDER_LABEL_SAMPLE")
                .and_then(|value| value.parse().ok()),
            select_all: variables.text("RUNEBENDER_SELECTALL").is_some(),
            proof_view: match variables.text("RUNEBENDER_PROOF_VIEW").as_deref() {
                Some("1") => Some(ProofView::Compare),
                Some("toggle") => Some(ProofView::Toggle),
                Some("before") => Some(ProofView::Before),
                Some("waterfall") => Some(ProofView::Waterfall),
                Some("text") => Some(ProofView::Text),
                _ => None,
            },
            proof_dark: variables.text("RUNEBENDER_PROOF_DARK").as_deref() == Some("1"),
            proof_text: variables.text("RUNEBENDER_PROOF_TEXT"),
            proof_menu: variables.text("RUNEBENDER_PROOF_MENU").as_deref() == Some("1"),
            preview_text: variables.text("RUNEBENDER_PREVIEW_TEXT"),
            selected: variables.text("RUNEBENDER_SELECTED"),
            preview: variables
                .text("RUNEBENDER_PREVIEW")
                .map(|view| match view.as_str() {
                    "pieces" => PreviewView::Pieces,
                    "model" => PreviewView::Model,
                    _ => PreviewView::Outline,
                }),
            neural_status: variables.text("RUNEBENDER_NEURAL_STATUS"),
            expand: variables
                .text("RUNEBENDER_EXPAND")
                .map(|keys| keys.split(',').map(|key| key.trim().to_owned()).collect())
                .unwrap_or_default(),
            #[cfg(unix)]
            graph_script: variables
                .text("RUNEBENDER_GRAPH_SCRIPT")
                .and_then(|value| value.parse().ok()),
            #[cfg(unix)]
            graph_expanded: variables.is_set("RUNEBENDER_GRAPH_EXPANDED"),
            open: variables.text("RUNEBENDER_OPEN"),
            collapsed: variables
                .text("RUNEBENDER_COLLAPSED")
                .map(|keys| {
                    keys.split(',')
                        .filter(|key| !key.is_empty())
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default(),
            hidden_docks: variables
                .text("RUNEBENDER_HIDDEN_DOCKS")
                .map(|docks| {
                    docks
                        .split(',')
                        .map(|dock| dock.trim().to_owned())
                        .collect()
                })
                .unwrap_or_default(),
            category: variables.text("RUNEBENDER_CAT"),
            script_group: variables.text("RUNEBENDER_SCRIPT").and_then(|label| {
                runebender::ui::sidebar::language_groups()
                    .iter()
                    .position(|group| group.label == label)
            }),
            #[cfg(not(target_arch = "wasm32"))]
            export: variables.text("RUNEBENDER_EXPORT").as_deref() == Some("1"),
            list: variables.text("RUNEBENDER_VIEW_MODE").as_deref() == Some("list"),
            rail: match variables.text("RUNEBENDER_RAIL").as_deref() {
                Some("ai") => Some(Rail::LocalAi),
                Some("chat") => Some(Rail::Chat),
                Some("scripts") => Some(Rail::Scripts),
                Some("shapes") => Some(Rail::Shapes),
                _ => None,
            },
            tool: match variables.text("RUNEBENDER_TOOL").as_deref() {
                Some("interpolation") => Tool::Interpolation,
                Some("hand") => Tool::Hand,
                Some("metaball") => Tool::Metaball,
                Some("measure") => Tool::Measure,
                Some("label") => Tool::Label,
                Some("text") => Tool::Text,
                Some("sketch") => Tool::Sketch,
                Some("shapes") => Tool::AiShape,
                _ => Tool::Select,
            },
            view: ViewOptions {
                thickness_reference: variables
                    .text("RUNEBENDER_THICKNESS_REFERENCE")
                    .and_then(|s| s.parse::<f64>().ok())
                    .filter(|x| x.is_finite() && *x > 0.0),
                synchronous_analysis,
                ..view_options(variables.text("RUNEBENDER_VIEW").as_deref())
            },
            axis: variables
                .text("RUNEBENDER_AXIS")
                .map(|spec| {
                    spec.split(',')
                        .filter_map(|pair| {
                            let (tag, value) = pair.split_once('=')?;
                            Some((tag.trim().to_owned(), value.trim().parse().ok()?))
                        })
                        .collect()
                })
                .unwrap_or_default(),
            master: variables.text("RUNEBENDER_MASTER"),
            show_layers: variables.is_set("RUNEBENDER_SHOW_LAYERS"),
            layer: variables.text("RUNEBENDER_LAYER"),
            show_background: variables.text("RUNEBENDER_BACKGROUND").as_deref() != Some("0"),
            mark_cloud: variables.text("RUNEBENDER_MARK_CLOUD").as_deref() == Some("1"),
            reference: variables.text("RUNEBENDER_REFERENCE").unwrap_or_default(),
            text: variables.text("RUNEBENDER_TEXT").unwrap_or_default(),
            text_features_disabled: variables
                .text("RUNEBENDER_TEXT_FEATURES_DISABLED")
                .map(|tags| {
                    tags.split(',')
                        .map(str::trim)
                        .filter(|tag| !tag.is_empty())
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default(),
            text_script: variables
                .text("RUNEBENDER_TEXT_SCRIPT")
                .filter(|value| !value.is_empty()),
            text_language: variables
                .text("RUNEBENDER_TEXT_LANGUAGE")
                .filter(|value| !value.is_empty()),
            preview_blur: variables
                .text("RUNEBENDER_PREVIEW_BLUR")
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|value| value.is_finite())
                .unwrap_or(0.0)
                .clamp(0.0, 8.0),
            preview_invert: variables.text("RUNEBENDER_PREVIEW_INVERT").as_deref() == Some("1"),
            script_draft: variables
                .text("RUNEBENDER_SCRIPT_DRAFT")
                .map(|content| ScriptDraft {
                    name: variables
                        .text("RUNEBENDER_SCRIPT_NAME")
                        .unwrap_or_else(|| "headless-recipe.py".into()),
                    content,
                    parameters: variables.text("RUNEBENDER_SCRIPT_PARAMETERS"),
                }),
            chat_sample: variables
                .os("RUNEBENDER_CHAT_SAMPLE")
                .map(|value| match value.to_str() {
                    Some("listening") => ChatSample::Listening,
                    Some("detail") => ChatSample::Detail,
                    Some("busy") => ChatSample::Busy,
                    Some("models") => ChatSample::Models,
                    _ => ChatSample::Exchange,
                }),
            model: variables
                .os("RUNEBENDER_MODEL")
                .filter(|dir| !dir.is_empty())
                .map(PathBuf::from),
            proposal_preview: variables.text("RUNEBENDER_PROPOSAL_PREVIEW"),
            nodes: variables
                .os("RUNEBENDER_NODES")
                .filter(|file| !file.is_empty())
                .map(PathBuf::from),
            graph_mode: variables.text("RUNEBENDER_MODE").as_deref() == Some("graph"),
            text_selection: variables
                .text("RUNEBENDER_TEXT_SELECTION")
                .and_then(|value| {
                    let (start, end) = value.split_once(':')?;
                    Some((start.parse().ok()?, end.parse().ok()?))
                }),
            nodes_content_fixture: variables.is_set("RUNEBENDER_NODES_CONTENT_FIXTURE"),
            in_window_menu: variables.text("RUNEBENDER_IN_WINDOW_MENU").is_some(),
            menu_open: variables.text("RUNEBENDER_MENU_OPEN"),
            specimen: variables
                .os("RUNEBENDER_SPECIMEN")
                .filter(|path| !path.is_empty())
                .map(PathBuf::from),
            specimen_state: match variables.text("RUNEBENDER_SPECIMEN_STATE").as_deref() {
                Some("ready") => Some(SpecimenCaptureState::Ready),
                Some("streaming") => Some(SpecimenCaptureState::Streaming),
                Some("complete") => Some(SpecimenCaptureState::Complete),
                _ => None,
            },
        }
    }
}

/// The canvas view options that a comma-separated list of names turns on.
fn view_options(spec: Option<&str>) -> ViewOptions {
    let mut view = ViewOptions::default();
    for name in spec
        .into_iter()
        .flat_map(|spec| spec.split(','))
        .map(str::trim)
    {
        match name {
            "comb" => view.comb = true,
            "stroke_width" | "thickness" | "ink_thickness" => {
                use runebender::analysis::thickness::Measurement;
                view.thickness = true;
                view.width_mode = if name == "ink_thickness" {
                    Measurement::InkThickness
                } else {
                    Measurement::StrokeWidth
                };
            }
            "continuity" => view.continuity = true,
            "colorize" => view.colorize = true,
            "handles" => view.handles = true,
            "segments" => view.segments = true,
            "bearings" => view.bearings = true,
            "popcount" => view.popcount = true,
            "components" => view.components = true,
            _ => {}
        }
    }
    view
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::application::controller::features::review::ReviewMode;
    use crate::application::state::workspace::Workspace;
    use std::collections::BTreeSet;
    use std::path::Path;

    /// Parse the options from name and value pairs instead of the environment.
    fn options(pairs: &[(&str, &str)]) -> LaunchOptions {
        LaunchOptions::from_variables(&Variables(&|name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(value))
        }))
    }

    #[cfg(not(feature = "experimental_graph_view"))]
    #[test]
    fn standard_builds_keep_graph_out_of_the_editor() {
        use crate::application::command::AppAction as A;
        use crate::application::menus;
        use crate::application::state::workspace::Mode;

        let mut workspace = Workspace::untitled().unwrap();
        let launch = options(&[
            ("RUNEBENDER_MODE", "graph"),
            ("RUNEBENDER_NODES", "missing.graph.json"),
        ]);
        let note = workspace.note.clone();
        launch.apply_to_document(&mut workspace);
        assert!(matches!(workspace.mode, Mode::Overview));
        assert_eq!(workspace.note, note);
        assert!(workspace.graph.open.is_none());

        assert!(!menus::MENUS.contains(&"Graph"));
        for action in [
            A::GraphTab,
            A::GraphNew,
            A::GraphOpen,
            A::GraphSave,
            A::GraphRun,
        ] {
            assert!(menus::entry_for_action(action).is_none());
            workspace.dispatch(action);
        }
        assert!(matches!(workspace.mode, Mode::Overview));
        assert!(workspace.graph.open.is_none());
    }

    fn documentation() -> String {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/UI-DESIGN.md");
        std::fs::read_to_string(path).expect("docs/UI-DESIGN.md is readable")
    }

    /// The table rows under one heading of the documentation.
    fn table_rows(documentation: &str, heading: &str) -> Vec<String> {
        documentation
            .lines()
            .skip_while(|line| *line != heading)
            .skip(1)
            .take_while(|line| !line.starts_with('#'))
            .filter(|line| line.starts_with("| `RUNEBENDER_"))
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn the_variable_table_matches_the_documentation() {
        let expected: Vec<String> = VARIABLES
            .iter()
            .map(|variable| {
                format!(
                    "| `{}={}` | {} |",
                    variable.name,
                    variable.value.replace('|', "\\|"),
                    variable.help
                )
            })
            .collect();
        let documented = table_rows(&documentation(), "### Launch variables");
        assert_eq!(
            documented, expected,
            "the Launch variables table in docs/UI-DESIGN.md must repeat VARIABLES row for row"
        );
    }

    #[test]
    fn variable_names_are_unique() {
        let names: BTreeSet<_> = VARIABLES.iter().map(|variable| variable.name).collect();
        assert_eq!(names.len(), VARIABLES.len());
    }

    #[test]
    fn every_variable_in_the_source_is_documented() {
        fn collect(directory: &Path, names: &mut BTreeSet<String>) {
            for entry in std::fs::read_dir(directory).expect("the source tree is readable") {
                let path = entry.expect("a directory entry is readable").path();
                if path.is_dir() {
                    collect(&path, names);
                } else if path.extension().is_some_and(|extension| extension == "rs") {
                    let text = std::fs::read_to_string(&path).expect("a source file is readable");
                    for (start, _) in text.match_indices("RUNEBENDER_") {
                        let name: String = text[start..]
                            .chars()
                            .take_while(|c| {
                                c.is_ascii_uppercase() || c.is_ascii_digit() || *c == '_'
                            })
                            .collect();
                        // A name that ends with an underscore is a prefix in prose, not a variable.
                        if !name.ends_with('_') {
                            names.insert(name);
                        }
                    }
                }
            }
        }

        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut names = BTreeSet::new();
        for directory in [
            "src",
            "benches",
            "crates/runebender_core/src",
            "crates/runebender_editor/src",
            "crates/nufo/src",
        ] {
            collect(&root.join(directory), &mut names);
        }
        let documentation = documentation();
        let documented: BTreeSet<String> = [
            "### Launch variables",
            "### Variables that other code reads",
        ]
        .into_iter()
        .flat_map(|heading| table_rows(&documentation, heading))
        .filter_map(|row| {
            let name = row.strip_prefix("| `")?;
            let end = name.find(['=', '`'])?;
            Some(name[..end].to_owned())
        })
        .collect();
        let missing: Vec<_> = names.difference(&documented).collect();
        assert!(
            missing.is_empty(),
            "docs/UI-DESIGN.md has no row for {missing:?}"
        );
        let stale: Vec<_> = documented.difference(&names).collect();
        assert!(
            stale.is_empty(),
            "docs/UI-DESIGN.md documents {stale:?}, which the source does not name"
        );
    }

    #[test]
    fn no_variable_gives_a_window_and_no_capture() {
        let options = options(&[]);
        assert_eq!(options.capture, None);
        assert!(!options.frame_stats);
        assert_eq!(options.frame_times, None);
    }

    #[test]
    fn a_capture_reads_its_size_and_scale() {
        let capture = options(&[("RUNEBENDER_SCREENSHOT", "/tmp/frame.png")]).capture;
        assert_eq!(
            capture,
            Some(CaptureOptions {
                path: "/tmp/frame.png".into(),
                panel_layout: false,
                size: (1100, 720),
                scale: 1.0,
            })
        );
        let capture = options(&[
            ("RUNEBENDER_SCREENSHOT", "/tmp/frame.png"),
            ("RUNEBENDER_SIZE", " 1500 x 2200 "),
            ("RUNEBENDER_SCALE", "2"),
            ("RUNEBENDER_COMMAND_LAYOUT", "1"),
        ])
        .capture
        .expect("the capture path is set");
        assert_eq!(capture.size, (1500, 2200));
        assert_eq!(capture.scale, 2.0);
        assert!(capture.panel_layout);
        let canonical = options(&[
            ("RUNEBENDER_SCREENSHOT", "/tmp/frame.png"),
            ("RUNEBENDER_PANEL_LAYOUT", "1"),
        ]);
        assert!(canonical.capture.unwrap().panel_layout);
        // A size or scale that does not parse falls back to the default.
        let capture = options(&[
            ("RUNEBENDER_SCREENSHOT", "/tmp/frame.png"),
            ("RUNEBENDER_SIZE", "wide"),
            ("RUNEBENDER_SCALE", "-1"),
        ])
        .capture
        .expect("the capture path is set");
        assert_eq!(capture.size, (1100, 720));
        assert_eq!(capture.scale, 1.0);
    }

    #[cfg(unix)]
    #[test]
    fn every_row_of_the_table_is_parsed() {
        let read = std::cell::RefCell::new(BTreeSet::new());
        LaunchOptions::from_variables(&Variables(&|name| {
            read.borrow_mut().insert(name.to_owned());
            Some(OsString::from("1"))
        }));
        let rows: BTreeSet<String> = VARIABLES
            .iter()
            .map(|variable| variable.name.to_owned())
            .collect();
        assert_eq!(read.into_inner(), rows);
    }

    #[test]
    fn the_proof_view_names_its_page() {
        let view = |value| options(&[("RUNEBENDER_PROOF_VIEW", value)]).proof_view;
        assert_eq!(view("1"), Some(ProofView::Compare));
        assert_eq!(view("toggle"), Some(ProofView::Toggle));
        assert_eq!(view("before"), Some(ProofView::Before));
        assert_eq!(view("waterfall"), Some(ProofView::Waterfall));
        assert_eq!(view("text"), Some(ProofView::Text));
        assert_eq!(view("yes"), None);
        assert_eq!(options(&[]).proof_view, None);
    }

    #[cfg(unix)]
    #[test]
    fn launch_glyph_keeps_the_explicit_proposal_in_the_text_proof() {
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/core/Core-Regular.ufo");
        let font = crate::application::state::font_model::FontModel::open(&fixture).unwrap();
        let mut app = Workspace::from_model(font).unwrap();
        options(&[("RUNEBENDER_GLYPH", "A"), ("RUNEBENDER_PROOF_SAMPLE", "1")]).apply(&mut app);
        app.open_glyph(app.font.index_of("B").unwrap());
        app.preview.proof_view = true;
        let launch = options(&[
            ("RUNEBENDER_GLYPH", "A"),
            ("RUNEBENDER_PROPOSAL_PREVIEW", "wider-sample"),
            ("RUNEBENDER_PROOF_VIEW", "text"),
            ("RUNEBENDER_PROOF_TEXT", "Atlas Avenue"),
        ]);
        launch.apply_to_document(&mut app);
        launch.apply(&mut app);
        assert_eq!(app.review.mode, ReviewMode::Text);
        assert_eq!(app.review_sample_text(), "Atlas Avenue");
        assert_eq!(
            app.review_comparison().proposal_task.as_deref(),
            Some("wider-sample")
        );
    }

    #[test]
    fn switches_compare_their_value_or_only_their_presence() {
        // RUNEBENDER_PROOF_DARK needs the value 1; RUNEBENDER_SELECTALL needs any Unicode value.
        assert!(!options(&[("RUNEBENDER_PROOF_DARK", "true")]).proof_dark);
        assert!(options(&[("RUNEBENDER_PROOF_DARK", "1")]).proof_dark);
        assert!(options(&[("RUNEBENDER_SELECTALL", "")]).select_all);
        assert!(!options(&[]).select_all);
    }

    #[test]
    fn expanded_sections_are_trimmed_keys() {
        let options = options(&[("RUNEBENDER_EXPAND", "Kerning, Groups")]);
        assert_eq!(options.expand, ["Kerning", "Groups"]);
    }

    #[test]
    fn list_variables_keep_their_own_trimming() {
        let options = options(&[
            ("RUNEBENDER_COLLAPSED", "Kerning,,Groups "),
            ("RUNEBENDER_HIDDEN_DOCKS", " left,right"),
            ("RUNEBENDER_TEXT_FEATURES_DISABLED", "liga, ,kern"),
            ("RUNEBENDER_AXIS", "wght=500, wdth = 80,opsz,ital=x"),
        ]);
        assert_eq!(options.collapsed, ["Kerning", "Groups "]);
        assert_eq!(options.hidden_docks, ["left", "right"]);
        assert_eq!(options.text_features_disabled, ["liga", "kern"]);
        assert_eq!(
            options.axis,
            [("wght".to_owned(), 500.0), ("wdth".to_owned(), 80.0)]
        );
    }

    #[test]
    fn a_window_starts_with_the_default_tool_and_background() {
        let options = options(&[]);
        assert_eq!(options.tool, Tool::Select);
        assert!(options.show_background);
        assert_eq!(options.preview_blur, 0.0);
        assert!(!options.view.comb && !options.view.thickness && !options.view.continuity);
        assert!(!options.view.maintain_g2);
        assert_eq!(options.chat_sample, None);
        assert_eq!(options.script_draft, None);
    }

    #[test]
    fn values_parse_into_their_types() {
        let options = options(&[
            ("RUNEBENDER_TOOL", "metaball"),
            ("RUNEBENDER_BACKGROUND", "0"),
            ("RUNEBENDER_PREVIEW_BLUR", "12"),
            ("RUNEBENDER_VIEW", "comb, handles,unknown"),
            ("RUNEBENDER_CHAT_SAMPLE", "yes"),
            ("RUNEBENDER_SCRIPT_DRAFT", "print()"),
            ("RUNEBENDER_MODEL", ""),
        ]);
        assert_eq!(options.tool, Tool::Metaball);
        assert!(!options.show_background);
        assert_eq!(options.preview_blur, 8.0);
        assert!(options.view.comb && options.view.handles && !options.view.thickness);
        assert_eq!(options.chat_sample, Some(ChatSample::Exchange));
        assert_eq!(
            options.script_draft,
            Some(ScriptDraft {
                name: "headless-recipe.py".into(),
                content: "print()".into(),
                parameters: None,
            })
        );
        // An empty model folder counts as unset.
        assert_eq!(options.model, None);
    }

    #[test]
    fn a_capture_compiles_on_the_calling_thread() {
        assert_eq!(options(&[]).compile_mode, CompileMode::Background);
        let options = options(&[("RUNEBENDER_SCREENSHOT", "/tmp/frame.png")]);
        assert_eq!(options.compile_mode, CompileMode::Blocking);
    }

    #[test]
    fn unit_tests_compile_on_the_calling_thread() {
        assert_eq!(CompileMode::current(), CompileMode::Blocking);
    }

    #[test]
    fn a_text_selection_needs_two_offsets() {
        let selection = |value| options(&[("RUNEBENDER_TEXT_SELECTION", value)]).text_selection;
        assert_eq!(selection("1:4"), Some((1, 4)));
        assert_eq!(selection("1"), None);
        assert_eq!(selection("1:x"), None);
    }

    #[test]
    fn frame_statistics_need_only_a_set_variable() {
        assert!(options(&[("RUNEBENDER_FRAME_STATS", "")]).frame_stats);
    }

    #[test]
    fn frame_times_keep_the_target_as_given() {
        let target = options(&[("RUNEBENDER_FRAME_TIMES", "frames.log")]).frame_times;
        assert_eq!(target, Some(OsString::from("frames.log")));
    }
}
