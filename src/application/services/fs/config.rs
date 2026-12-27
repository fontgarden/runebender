// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The config file, read once at startup.
//!
//! `$XDG_CONFIG_HOME/runebender/config.toml`, or `~/.config/runebender/config.toml`, the file the
//! GPUI shell reads too. Everything in it is optional, and sections this shell does not use are
//! skipped, so both shells and other tools can keep their settings in one file. A file that is
//! missing or malformed is the same as no file: a broken config must not stop a font opening.
//!
//! ```toml
//! [editing]
//! grid = 2          # moved points snap to this many units; 0 turns snapping off; default 1
//! nudge = 2         # an arrow key moves this far; default one grid step
//! shift_nudge = 8   # Shift and an arrow key; default four nudges
//! command_nudge = 64 # Command, Shift and an arrow key; default eight Shift nudges
//!
//! [neural]
//! post_opentype = "/path/to/post-opentype"  # training requires a configured checkout
//! train_host = "trainer"   # optional SSH host; defaults to local training
//! epochs = 800
//! sample_epochs = 200   # a run on one sample alone
//!
//! [specimen]
//! drawbot = "~/GH/repos/drawbot-skia/.venv"  # a virtual environment, or its bin/drawbot
//! designbot = "~/.cargo/bin/designbot"        # default: designbot on PATH
//! ```

use std::path::PathBuf;

use serde::Deserialize;

/// What the file can say to this shell. Every field is optional.
#[derive(Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub(crate) struct Config {
    /// How points move and snap.
    pub editing: Editing,
    /// Training neural fonts from a `.nufo` source.
    pub neural: NeuralConfig,
    /// Where the specimen script renderers are.
    pub specimen: SpecimenConfig,
}

/// The `[specimen]` section: renderer locations for specimen script nodes. A leading `~/` is the
/// home folder. Unset entries use `PATH`; `DESIGNBOT_BIN` and `DRAWBOT_BIN` override both.
#[derive(Debug, Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct SpecimenConfig {
    /// The `designbot` executable.
    pub designbot: Option<String>,
    /// The `drawbot` executable, or the virtual environment that holds it.
    pub drawbot: Option<String>,
}

/// A configured path with a leading `~/` expanded to the home folder.
fn expand_home(path: &str) -> PathBuf {
    match (path.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => PathBuf::from(path),
    }
}

/// The `[neural]` section.
#[derive(Debug, Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct NeuralConfig {
    /// The post-opentype checkout that holds the training script and tools.
    pub post_opentype: Option<PathBuf>,
    /// The ssh host that trains; empty for this machine only.
    pub train_host: Option<String>,
    /// Epochs of one training run.
    pub epochs: Option<u32>,
    /// Epochs of a run on one sample alone.
    pub sample_epochs: Option<u32>,
}

/// Where training happens and for how long, with the defaults filled in.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Neural {
    pub post_opentype: Option<PathBuf>,
    pub train_host: Option<String>,
    pub epochs: u32,
    pub sample_epochs: u32,
}

/// The training settings in effect, set once at startup.
static NEURAL: std::sync::OnceLock<Neural> = std::sync::OnceLock::new();

/// Where training happens and for how long.
pub(crate) fn neural() -> Neural {
    NEURAL.get_or_init(|| Config::default().neural()).clone()
}

/// The `[editing]` section.
#[derive(Debug, Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Editing {
    /// Default design standard (`"font-garden"` or `"google-fonts"`).
    pub standard: Option<String>,
    /// The design grid, in font units; zero turns snapping off.
    pub grid: Option<f64>,
    /// How far an arrow key moves a selection, in font units.
    pub nudge: Option<f64>,
    /// How far Shift and an arrow key move a selection, in font units.
    pub shift_nudge: Option<f64>,
    /// How far Command, Shift and an arrow key move a selection, in font units.
    pub command_nudge: Option<f64>,
}

/// How far the arrow keys move a selection, in font units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Nudge {
    /// An arrow key alone.
    pub step: f64,
    /// Shift and an arrow key.
    pub shift: f64,
    /// Command, Shift and an arrow key, for large moves.
    pub command: f64,
}

impl Nudge {
    /// The distance for one arrow press with these modifiers.
    pub(crate) fn for_modifiers(self, shift: bool, command: bool) -> f64 {
        match (shift, command) {
            (true, true) => self.command,
            (true, false) => self.shift,
            _ => self.step,
        }
    }
}

/// The nudge distances in effect, set once at startup.
static NUDGE: std::sync::OnceLock<Nudge> = std::sync::OnceLock::new();

/// Startup default copied into each editor session; the font engine never reads this state.
static GRID: std::sync::OnceLock<f64> = std::sync::OnceLock::new();

/// Explicit `[editing].grid` override from `config.toml`, when set.
static EXPLICIT_GRID: std::sync::OnceLock<Option<f64>> = std::sync::OnceLock::new();

/// Default design standard read once at startup.
static STANDARD: std::sync::OnceLock<runebender::font::standard::DesignStandard> =
    std::sync::OnceLock::new();

pub(crate) fn design_standard() -> runebender::font::standard::DesignStandard {
    *STANDARD.get_or_init(|| Config::default().design_standard())
}

pub(crate) fn grid_spacing() -> f64 {
    *GRID.get_or_init(|| Config::default().grid())
}

/// Grid spacing for a document using `standard`: honors an explicit `[editing].grid` setting,
/// otherwise uses `standard`'s default editor grid spacing (`2.0` for `Font.Garden`, `1.0` for
/// `Google Fonts`).
pub(crate) fn grid_spacing_for_standard(
    standard: runebender::font::standard::DesignStandard,
) -> f64 {
    EXPLICIT_GRID
        .get_or_init(|| Config::default().explicit_grid())
        .unwrap_or_else(|| standard.spec().grid.editor_grid_spacing)
}

/// How far the arrow keys move a selection, in font units.
pub(crate) fn nudge() -> Nudge {
    *NUDGE.get_or_init(|| Config::default().nudge())
}

impl Config {
    /// The active design standard from `[editing].standard`, defaulting to `Font.Garden`.
    fn design_standard(&self) -> runebender::font::standard::DesignStandard {
        self.editing
            .standard
            .as_deref()
            .and_then(|raw| raw.parse().ok())
            .unwrap_or_default()
    }

    /// The nudge distances this config gives, with the defaults filled in.
    fn nudge(&self) -> Nudge {
        let positive = |value: Option<f64>| value.filter(|v| v.is_finite() && *v > 0.0);
        let standard = self.design_standard();
        let grid = self.grid();
        let step = positive(self.editing.nudge).unwrap_or(if grid > 0.0 { grid } else { 1.0 });
        let default_shift = if self.editing.grid.is_none() && self.editing.nudge.is_none() {
            standard.spec().grid.shift_nudge
        } else {
            4.0 * step
        };
        let shift = positive(self.editing.shift_nudge).unwrap_or(default_shift);
        let default_command = if self.editing.grid.is_none()
            && self.editing.nudge.is_none()
            && self.editing.shift_nudge.is_none()
        {
            standard.spec().grid.command_nudge
        } else {
            8.0 * shift
        };
        Nudge {
            step,
            shift,
            command: positive(self.editing.command_nudge).unwrap_or(default_command),
        }
    }

    fn explicit_grid(&self) -> Option<f64> {
        self.editing
            .grid
            .filter(|grid| grid.is_finite() && *grid >= 0.0)
    }

    /// The design grid this config gives, with the default filled in from the active standard.
    fn grid(&self) -> f64 {
        self.explicit_grid()
            .unwrap_or_else(|| self.design_standard().spec().grid.editor_grid_spacing)
    }

    /// Training uses the local machine unless the user configures an SSH host.
    fn neural(&self) -> Neural {
        Neural {
            post_opentype: self.neural.post_opentype.clone(),
            train_host: self
                .neural
                .train_host
                .clone()
                .filter(|host| !host.is_empty()),
            epochs: self.neural.epochs.filter(|e| *e > 0).unwrap_or(800),
            sample_epochs: self.neural.sample_epochs.filter(|e| *e > 0).unwrap_or(200),
        }
    }

    /// Put this config into effect for the whole process. Only the first call sets the nudge.
    pub(crate) fn apply(&self) {
        let _ = STANDARD.set(self.design_standard());
        let _ = EXPLICIT_GRID.set(self.explicit_grid());
        let _ = GRID.set(self.grid());
        let _ = NUDGE.set(self.nudge());
        let _ = NEURAL.set(self.neural());
        runebender::formats::specimen_script::configure_tools(
            self.specimen.designbot.as_deref().map(expand_home),
            self.specimen.drawbot.as_deref().map(expand_home),
        );
    }
}

/// Where the file lives, whether or not it exists.
pub(crate) fn path() -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME")
        && !xdg.is_empty()
    {
        return Some(PathBuf::from(xdg).join("runebender/config.toml"));
    }
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config/runebender/config.toml"))
}

/// Parse a config from text.
pub(crate) fn parse(text: &str) -> Result<Config, toml::de::Error> {
    toml::from_str(text)
}

/// The config for this run, and a message when the file exists and cannot be used.
///
/// Never fails: a missing or bad file yields defaults.
/// A bad file is reported, because one unknown key discards every setting in it.
pub(crate) fn load() -> (Config, Option<String>) {
    let Some(path) = path() else {
        return (Config::default(), None);
    };
    match std::fs::read_to_string(&path) {
        Ok(text) => from_text(&text, &path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => (Config::default(), None),
        Err(error) => (
            Config::default(),
            Some(format!("Could not read {}: {error}", path.display())),
        ),
    }
}

/// The config in `text`, or the defaults and a message that names `path` and the error.
fn from_text(text: &str, path: &std::path::Path) -> (Config, Option<String>) {
    match parse(text) {
        Ok(config) => (config, None),
        Err(error) => {
            let reason = error.message();
            let place = error
                .span()
                .map(|span| text[..span.start.min(text.len())].matches('\n').count() + 1)
                .map(|line| format!(" line {line}"))
                .unwrap_or_default();
            (
                Config::default(),
                Some(format!(
                    "Settings ignored: {}{place}: {reason}",
                    path.display()
                )),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bad_file_yields_defaults_and_a_message_that_names_the_line() {
        let path = std::path::Path::new("/config/runebender/config.toml");
        let (config, message) = from_text("[editing]\ngird = 2\n", path);
        assert_eq!(config.specimen.drawbot, Config::default().specimen.drawbot);
        let message = message.expect("an unknown key is reported");
        assert!(message.contains("config.toml line 2"), "{message}");
        assert!(message.contains("gird"), "{message}");
        assert_eq!(from_text("", path).1, None);
    }

    #[test]
    fn training_has_no_implicit_checkout_or_ssh_host() {
        let settings = Config::default().neural();
        assert!(settings.train_host.is_none());
        assert!(settings.post_opentype.is_none());
    }

    #[test]
    fn the_specimen_section_names_renderers_with_home_expanded() {
        let config = parse("[specimen]\ndrawbot = \"~/venvs/drawbot\"\n").unwrap();
        assert_eq!(config.specimen.drawbot.as_deref(), Some("~/venvs/drawbot"));
        assert_eq!(config.specimen.designbot, None);
        if let Some(home) = std::env::var_os("HOME") {
            assert_eq!(
                expand_home("~/venvs/drawbot"),
                PathBuf::from(home).join("venvs/drawbot")
            );
        }
        assert_eq!(expand_home("/opt/drawbot"), PathBuf::from("/opt/drawbot"));
    }

    #[test]
    fn defaults_follow_font_garden_and_google_fonts_uses_one_unit_grid() {
        let config = Config::default();
        assert_eq!(
            config.design_standard(),
            runebender::font::standard::DesignStandard::FontGarden
        );
        assert_eq!(config.grid(), 2.0);
        assert_eq!(config.nudge(), nudge(2.0, 8.0, 64.0));

        let gf = parse("[editing]\nstandard = \"google-fonts\"\n").unwrap();
        assert_eq!(
            gf.design_standard(),
            runebender::font::standard::DesignStandard::GoogleFonts
        );
        assert_eq!(gf.grid(), 1.0);
        assert_eq!(gf.nudge(), nudge(1.0, 4.0, 32.0));
    }

    fn nudge(step: f64, shift: f64, command: f64) -> Nudge {
        Nudge {
            step,
            shift,
            command,
        }
    }

    #[test]
    fn command_shift_nudges_far_and_can_be_configured() {
        let config = parse("[editing]\ncommand_nudge = 100\n").unwrap();
        assert_eq!(config.nudge(), nudge(2.0, 8.0, 100.0));
        let n = config.nudge();
        assert_eq!(
            [
                n.for_modifiers(false, false),
                n.for_modifiers(true, false),
                n.for_modifiers(true, true),
                n.for_modifiers(false, true),
            ],
            [2.0, 8.0, 100.0, 2.0],
            "Command alone keeps the plain step"
        );
    }

    #[test]
    fn a_grid_sets_the_nudge_unless_the_nudge_is_given() {
        let config = parse("[editing]\ngrid = 2\n").unwrap();
        assert_eq!(
            (config.grid(), config.nudge()),
            (2.0, nudge(2.0, 8.0, 64.0))
        );
        let config = parse("[editing]\ngrid = 2\nshift_nudge = 10\n").unwrap();
        assert_eq!(config.nudge(), nudge(2.0, 10.0, 80.0));
        let config = parse("[editing]\ngrid = 0\n").unwrap();
        assert_eq!(
            (config.grid(), config.nudge()),
            (0.0, nudge(1.0, 4.0, 32.0)),
            "no snapping"
        );
    }

    #[test]
    fn other_sections_are_skipped_and_bad_values_fall_back() {
        let config =
            parse("theme = \"gray\"\n[quiver]\napi_key = \"x\"\n[editing]\ngrid = 4\n").unwrap();
        assert_eq!(config.grid(), 4.0);
        let config = parse("[editing]\ngrid = -3\nnudge = 0\n").unwrap();
        assert_eq!(
            (config.grid(), config.nudge()),
            (2.0, nudge(2.0, 8.0, 64.0))
        );
        assert!(
            parse("[editing]\ngird = 2\n").is_err(),
            "a misspelled key is reported"
        );
    }
}
