// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Specimen scripts: designer-written drawing code rendered against a compiled font.
//!
//! A script is `DesignBot` Rust (the default) or `DrawBot` Python (the fallback).
//! `DrawBot` comes from `DRAWBOT_BIN`, the `[specimen]` config, `~/Runebender/python`, or `PATH`.
//! The renderer writes the compiled font to a temporary TTF, prepends `FONT_PATH` and
//! `FONT_FAMILY`, and runs the installed `designbot` or `drawbot` command with a time limit.
//! The temporary directory is removed on success or failure.
//! DesignBot's script has a stable path in the user's private cache so Cargo can reuse its build.
//!
//! Known gaps:
//! - Scripts run with the designer's own permissions; they are trusted code, like a
//!   Python recipe, and are not sandboxed.
//! - `DesignBot` compiles the script with Cargo. The first render on a machine takes minutes
//!   while its dependency cache warms; later edits recompile only the script.

use std::fs::{self, File};
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::helper_process::{self, TemporaryDirectory, create_private_directory};

use super::designbot::{RendererIdentity, hash_executable, resolve_tool};

/// Largest script source accepted, in bytes.
pub const MAX_SCRIPT_BYTES: usize = 64 * 1024;
/// Largest image a script may produce, in bytes.
const MAX_SCRIPT_PNG_BYTES: u64 = 32 * 1024 * 1024;
/// `DesignBot` compiles the script; a cold Cargo cache needs minutes.
const DESIGNBOT_TIME_LIMIT: Duration = Duration::from_secs(300);
/// `DrawBot` interprets the script.
const DRAWBOT_TIME_LIMIT: Duration = Duration::from_secs(60);
/// Diagnostics kept from a failed render.
const MAX_DIAGNOSTIC_BYTES: u64 = 4096;

/// The language a script is written in.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum ScriptLanguage {
    /// `DesignBot` Rust, run by the `designbot` command.
    #[default]
    Designbot,
    /// `DrawBot` Python, run by the `drawbot` command from drawbot-skia.
    Drawbot,
}

impl ScriptLanguage {
    /// The language named by a node value, or `DesignBot`.
    pub fn from_name(name: Option<&str>) -> Self {
        match name {
            Some(name) if name.eq_ignore_ascii_case("drawbot") => Self::Drawbot,
            _ => Self::Designbot,
        }
    }

    /// The node value naming this language.
    pub fn name(self) -> &'static str {
        match self {
            Self::Designbot => "designbot",
            Self::Drawbot => "drawbot",
        }
    }

    /// The starter script a new node shows in this language.
    pub fn starter(self) -> &'static str {
        match self {
            Self::Designbot => EXAMPLES[0].designbot,
            Self::Drawbot => EXAMPLES[0].drawbot,
        }
    }
}

/// Drawing code and its language, carried in a proof recipe.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SpecimenScript {
    /// Which renderer runs the code.
    #[serde(default)]
    pub language: ScriptLanguage,
    /// The script source, without the `FONT_PATH` and `FONT_FAMILY` preamble.
    pub code: String,
}

impl SpecimenScript {
    /// Reject an empty or oversized script.
    pub fn validate(&self) -> Result<(), String> {
        if self.code.trim().is_empty() {
            return Err("the script has no code".into());
        }
        if self.code.len() > MAX_SCRIPT_BYTES {
            return Err(format!("a script holds at most {MAX_SCRIPT_BYTES} bytes"));
        }
        Ok(())
    }
}

/// Renderer locations from the application config, used when no environment variable names one.
static CONFIGURED: std::sync::OnceLock<ConfiguredTools> = std::sync::OnceLock::new();

#[derive(Debug, Default)]
struct ConfiguredTools {
    designbot: Option<std::path::PathBuf>,
    drawbot: Option<std::path::PathBuf>,
}

/// Set where `designbot` and `drawbot` are, from the application config. Each path may name the
/// executable or a Python virtual environment holding it in `bin/`. Only the first call counts.
pub fn configure_tools(designbot: Option<std::path::PathBuf>, drawbot: Option<std::path::PathBuf>) {
    let _ = CONFIGURED.set(ConfiguredTools { designbot, drawbot });
}

/// The renderer for a language: its environment variable, then the config, then Runebender's
/// Python environment for `DrawBot`, then `PATH`.
fn renderer(language: ScriptLanguage) -> Result<std::path::PathBuf, String> {
    let (variable, name, label) = match language {
        ScriptLanguage::Designbot => ("DESIGNBOT_BIN", "designbot", "DesignBot"),
        ScriptLanguage::Drawbot => ("DRAWBOT_BIN", "drawbot", "DrawBot"),
    };
    let configured = CONFIGURED.get().and_then(|tools| match language {
        ScriptLanguage::Designbot => tools.designbot.clone(),
        ScriptLanguage::Drawbot => tools.drawbot.clone(),
    });
    if std::env::var_os(variable).is_none()
        && let Some(path) = configured
    {
        // A virtual environment names its folder; its commands are in `bin/`.
        let path = if path.is_dir() {
            path.join("bin").join(name)
        } else {
            path
        };
        return if path.is_file() {
            std::path::absolute(path).map_err(|error| format!("{label} unavailable: {error}"))
        } else {
            Err(format!(
                "{label} unavailable: the configured path {} is not a file",
                path.display()
            ))
        };
    }
    if std::env::var_os(variable).is_none()
        && language == ScriptLanguage::Drawbot
        && let Some(path) = crate::workflows::python_environment::command(name)
    {
        return std::path::absolute(path).map_err(|error| format!("{label} unavailable: {error}"));
    }
    resolve_tool(variable, name, label)
}

/// Rendered script image and the renderer that drew it.
#[derive(Debug)]
pub struct RenderedSpecimenScript {
    /// PNG bytes.
    pub png: Vec<u8>,
    /// Entrypoint file identity for this invocation.
    pub renderer: RendererIdentity,
}

/// Render a script against compiled font bytes. Runs off the UI thread.
pub fn render(script: &SpecimenScript, font: &[u8]) -> Result<RenderedSpecimenScript, String> {
    script.validate()?;
    let temporary =
        TemporaryDirectory::new("runebender-specimen-script").map_err(|error| error.to_string())?;
    let dir = temporary.path();
    let font_path = dir.join("font.ttf");
    fs::write(&font_path, font).map_err(|error| error.to_string())?;
    let family = family_name(font)?;
    let output = dir.join("specimen.png");
    let (label, executable, arguments, limit, extra_environment, _cache_lock) = match script
        .language
    {
        ScriptLanguage::Designbot => {
            let executable = renderer(ScriptLanguage::Designbot)?;
            let code = format!(
                "#[allow(dead_code)]\nconst FONT_PATH: &str = {};\n#[allow(dead_code)]\nconst FONT_FAMILY: &str = {};\n\n{}",
                rust_string(&font_path.to_string_lossy()),
                rust_string(&family),
                script.code,
            );
            let cache_home = specimen_cache_home()?;
            let (source, lock) = write_cached_script(&cache_home, &code).map_err(|error| {
                format!(
                    "DesignBot specimen cache in {}: {error}",
                    cache_home.display()
                )
            })?;
            (
                "DesignBot",
                executable,
                vec![
                    "--render".into(),
                    source.into_os_string(),
                    "--output".into(),
                    output.clone().into_os_string(),
                    "--raw".into(),
                ],
                DESIGNBOT_TIME_LIMIT,
                &["CARGO_HOME", "RUSTUP_HOME"][..],
                Some(lock),
            )
        }
        ScriptLanguage::Drawbot => {
            let source_path = dir.join("specimen.py");
            let code = format!(
                "FONT_PATH = {}\nFONT_FAMILY = {}\n\n{}",
                python_string(&font_path.to_string_lossy()),
                python_string(&family),
                script.code,
            );
            fs::write(&source_path, code).map_err(|error| error.to_string())?;
            (
                "DrawBot",
                renderer(ScriptLanguage::Drawbot).map_err(|error| {
                    format!(
                        "{error}; install drawbot-skia in ~/Runebender/python, or set drawbot under [specimen] in ~/.config/runebender/config.toml"
                    )
                })?,
                vec![source_path.into_os_string(), output.clone().into_os_string()],
                DRAWBOT_TIME_LIMIT,
                &[][..],
                None,
            )
        }
    };
    let executable_sha256 = hash_executable(&executable)?;
    let errors = dir.join("errors.txt");
    let mut child = helper_process::command(&executable, extra_environment)
        .args(&arguments)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(File::create(&errors).map_err(|error| error.to_string())?)
        .spawn()
        .map_err(|error| format!("{label} unavailable: {error}"))?;
    let start = Instant::now();
    loop {
        match child.try_wait().map_err(|error| error.to_string())? {
            Some(status) if status.success() => break,
            Some(_) => return Err(format!("{label} script failed: {}", diagnostics(&errors))),
            None if start.elapsed() > limit => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "{label} script exceeded {} seconds",
                    limit.as_secs()
                ));
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    }
    let size = std::fs::metadata(&output)
        .map_err(|_| format!("{label} script wrote no image: {}", diagnostics(&errors)))?
        .len();
    if size > MAX_SCRIPT_PNG_BYTES {
        return Err("the script image exceeds 32 MiB".into());
    }
    let png = std::fs::read(&output).map_err(|error| error.to_string())?;
    if !png.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err(format!("{label} script did not write a PNG"));
    }
    if hash_executable(&executable)? != executable_sha256 {
        return Err(format!("{label} executable changed during rendering"));
    }
    Ok(RenderedSpecimenScript {
        png,
        renderer: RendererIdentity {
            executable_path: executable.to_string_lossy().into_owned(),
            executable_sha256,
            command: match script.language {
                ScriptLanguage::Designbot => "--render specimen.rs --output specimen.png --raw",
                ScriptLanguage::Drawbot => "specimen.py specimen.png",
            }
            .into(),
        },
    })
}

fn specimen_cache_home() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from)
        && path.is_absolute()
    {
        return Ok(path);
    }
    let home = std::env::home_dir()
        .filter(|path| path.is_absolute())
        .ok_or("DesignBot needs an absolute user cache or home directory")?;
    Ok(home.join(if cfg!(target_os = "macos") {
        "Library/Caches"
    } else if cfg!(windows) {
        "AppData/Local"
    } else {
        ".cache"
    }))
}

fn write_cached_script(cache_home: &Path, code: &str) -> io::Result<(PathBuf, File)> {
    let directory = designbot_cache_directory(cache_home)?;
    // DesignBot keys its Cargo build by the source path.
    // Hold the file lock through the render so concurrent editors use the same path safely.
    let lock = lock_cached_script(&directory.join("render.lock"))?;
    let source = directory.join("specimen.rs");
    match fs::symlink_metadata(&source) {
        Ok(metadata) if !metadata.is_file() => return Err(invalid_cache_entry(&source)),
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let stage = TemporaryDirectory::new_in(&directory, "stage")?;
    let staged = stage.path().join("specimen.rs");
    fs::write(&staged, code)?;
    fs::rename(staged, &source)?;
    Ok((source, lock))
}

fn designbot_cache_directory(cache_home: &Path) -> io::Result<PathBuf> {
    let cache_home: PathBuf = cache_home.components().collect();
    fs::create_dir_all(&cache_home)?;
    let metadata = fs::symlink_metadata(&cache_home)?;
    verify_cache_directory(&cache_home, &metadata, false)?;
    let cache_home = cache_home.canonicalize()?;
    #[cfg(unix)]
    verify_cache_ancestors(&cache_home)?;
    let runebender = cache_home.join("runebender");
    let specimen = runebender.join("designbot-specimen");
    for (directory, private) in [(&runebender, false), (&specimen, true)] {
        match create_private_directory(directory) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        verify_cache_directory(directory, &fs::symlink_metadata(directory)?, private)?;
    }
    Ok(specimen)
}

fn invalid_cache_entry(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!(
            "unsafe cache entry at {}: expected an owned, protected file or directory without a symbolic link",
            path.display()
        ),
    )
}

fn verify_cache_directory(path: &Path, metadata: &fs::Metadata, _private: bool) -> io::Result<()> {
    if !metadata.is_dir() {
        return Err(invalid_cache_entry(path));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let mode = metadata.mode() & 0o7777;
        if metadata.uid() != rustix::process::geteuid().as_raw()
            || mode & 0o022 != 0
            || (_private && mode != 0o700)
        {
            return Err(invalid_cache_entry(path));
        }
    }
    Ok(())
}

#[cfg(unix)]
fn verify_cache_ancestors(cache_home: &Path) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt as _;

    let user = rustix::process::geteuid().as_raw();
    let mut directory = PathBuf::new();
    for component in cache_home.components() {
        directory.push(component);
        let metadata = fs::symlink_metadata(&directory)?;
        // A sticky system directory can contain a private cache root, for example in tests.
        if !metadata.is_dir()
            || (metadata.uid() != user && metadata.uid() != 0)
            || (metadata.mode() & 0o022 != 0 && metadata.mode() & 0o1000 == 0)
        {
            return Err(invalid_cache_entry(&directory));
        }
    }
    Ok(())
}

fn lock_cached_script(path: &Path) -> io::Result<File> {
    #[cfg(unix)]
    let lock = {
        use std::os::unix::fs::MetadataExt as _;

        use rustix::fs::{Mode, OFlags, open};

        let flags =
            OFlags::CREATE | OFlags::RDWR | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let lock = File::from(open(path, flags, Mode::RUSR | Mode::WUSR)?);
        let metadata = lock.metadata()?;
        if !metadata.is_file()
            || metadata.nlink() != 1
            || metadata.uid() != rustix::process::geteuid().as_raw()
            || metadata.mode() & 0o077 != 0
        {
            return Err(invalid_cache_entry(path));
        }
        lock
    };
    #[cfg(not(unix))]
    let lock = {
        match fs::symlink_metadata(path) {
            Ok(metadata) if !metadata.is_file() => return Err(invalid_cache_entry(path)),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?
    };
    lock.lock()?;
    Ok(lock)
}

/// The family name a renderer selects the compiled font by.
fn family_name(font: &[u8]) -> Result<String, String> {
    use skrifa::MetadataProvider as _;
    let font = skrifa::FontRef::new(font).map_err(|error| error.to_string())?;
    let name = |id| {
        font.localized_strings(id)
            .english_or_first()
            .map(|name| name.chars().collect::<String>())
            .filter(|name| !name.is_empty())
    };
    name(skrifa::string::StringId::TYPOGRAPHIC_FAMILY_NAME)
        .or_else(|| name(skrifa::string::StringId::FAMILY_NAME))
        .ok_or_else(|| "the compiled font has no family name".into())
}

/// The last diagnostics a failed renderer wrote.
fn diagnostics(path: &Path) -> String {
    let mut text = String::new();
    if let Ok(file) = std::fs::File::open(path) {
        let length = file.metadata().map_or(0, |metadata| metadata.len());
        let mut file = file;
        if length > MAX_DIAGNOSTIC_BYTES {
            use std::io::Seek as _;
            let _ = file.seek(std::io::SeekFrom::Start(length - MAX_DIAGNOSTIC_BYTES));
        }
        let mut bytes = Vec::new();
        let _ = file.take(MAX_DIAGNOSTIC_BYTES).read_to_end(&mut bytes);
        text = String::from_utf8_lossy(&bytes).trim().to_owned();
    }
    if text.is_empty() {
        "no diagnostics".into()
    } else {
        text
    }
}

fn rust_string(value: &str) -> String {
    format!("{value:?}")
}

fn python_string(value: &str) -> String {
    let mut quoted = String::from("\"");
    for character in value.chars() {
        match character {
            '\\' => quoted.push_str("\\\\"),
            '"' => quoted.push_str("\\\""),
            '\n' => quoted.push_str("\\n"),
            other => quoted.push(other),
        }
    }
    quoted.push('"');
    quoted
}

/// A worked specimen script, written in both languages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScriptExample {
    /// The name the add menu shows.
    pub title: &'static str,
    /// The `DesignBot` Rust version.
    pub designbot: &'static str,
    /// The `DrawBot` Python version.
    pub drawbot: &'static str,
}

impl ScriptExample {
    /// This example in a language.
    pub fn code(self, language: ScriptLanguage) -> &'static str {
        match language {
            ScriptLanguage::Designbot => self.designbot,
            ScriptLanguage::Drawbot => self.drawbot,
        }
    }
}

/// The examples the add menu offers; the first is a new node's starter.
pub const EXAMPLES: [ScriptExample; 3] = [
    ScriptExample {
        title: "Waterfall",
        designbot: DESIGNBOT_WATERFALL,
        drawbot: DRAWBOT_WATERFALL,
    },
    ScriptExample {
        title: "Character set",
        designbot: DESIGNBOT_CHARACTER_SET,
        drawbot: DRAWBOT_CHARACTER_SET,
    },
    ScriptExample {
        title: "Poster",
        designbot: DESIGNBOT_POSTER,
        drawbot: DRAWBOT_POSTER,
    },
];

/// A sample line at falling sizes, top to bottom.
const DESIGNBOT_WATERFALL: &str = r#"use designbot::prelude::*;

fn main() {
    let (width, height) = (2048.0, 1024.0);
    let mut ctx = Canvas::new(width, height);
    let mut renderer = Renderer::new(width as u32, height as u32);
    renderer.load_font(FONT_PATH).expect("the open font");

    ctx.background(Color::gray(10));
    ctx.fill(Color::gray(245)).font(FONT_FAMILY);

    let sample = "The quick brown fox jumps over the lazy dog";
    let margin = width * 0.04;
    let mut y = height - margin * 2.0;
    for size in [96.0, 72.0, 60.0, 48.0, 36.0, 28.0, 24.0, 18.0, 14.0, 12.0] {
        if y < margin {
            break;
        }
        ctx.font_size(size).text(sample, margin, y);
        y -= size * 1.8;
    }

    renderer.render_to_png(&ctx, "specimen.png").unwrap();
}
"#;

const DRAWBOT_WATERFALL: &str = r#"WIDTH, HEIGHT = 2048, 1024
newPage(WIDTH, HEIGHT)

fill(0.04)
rect(0, 0, WIDTH, HEIGHT)

sample = "The quick brown fox jumps over the lazy dog"
margin = WIDTH * 0.04
y = HEIGHT - margin * 2.0
fill(0.96)
for size in [96, 72, 60, 48, 36, 28, 24, 18, 14, 12]:
    if y < margin:
        break
    font(FONT_PATH, size)
    text(sample, (margin, y))
    y -= size * 1.8
"#;

/// The basic character set, top-left aligned and as large as the page allows.
const DESIGNBOT_CHARACTER_SET: &str = r#"use designbot::prelude::*;

fn main() {
    let (width, height) = (2048.0, 2048.0);
    let mut ctx = Canvas::new(width, height);
    let mut renderer = Renderer::new(width as u32, height as u32);
    renderer.load_font(FONT_PATH).expect("the open font");

    let lines = [
        "ABCDEFGHI", "JKLMNOPQR", "STUVWXYZ",
        "abcdefghi", "jklmnopqr", "stuvwxyz", "0123456789",
    ];
    let margin = 144.0;
    let leading = 1.15;
    // The widest line sets the size, unless the lines run out of height first.
    let widest = lines
        .iter()
        .map(|line| renderer.text_width(line, Some(FONT_FAMILY), 100.0, &[]))
        .fold(0.0, f64::max);
    let by_width = (width - margin * 2.0) / widest * 100.0;
    let by_height = (height - margin * 2.0) / (lines.len() as f64 * leading);
    let size = by_width.min(by_height);

    ctx.background(Color::gray(10));
    ctx.fill(Color::gray(245)).font(FONT_FAMILY).font_size(size);
    ctx.text_align(TextAlign::Left);
    let mut y = height - margin - size * 0.95;
    for line in lines {
        ctx.text(line, margin, y);
        y -= size * leading;
    }

    renderer.render_to_png(&ctx, "specimen.png").unwrap();
}
"#;

const DRAWBOT_CHARACTER_SET: &str = r#"WIDTH, HEIGHT = 2048, 2048
newPage(WIDTH, HEIGHT)

fill(0.04)
rect(0, 0, WIDTH, HEIGHT)

lines = ["ABCDEFGHI", "JKLMNOPQR", "STUVWXYZ",
         "abcdefghi", "jklmnopqr", "stuvwxyz", "0123456789"]
margin = 144
leading = 1.15
# The widest line sets the size, unless the lines run out of height first.
font(FONT_PATH, 100)
widest = max(textSize(line)[0] for line in lines)
size = min((WIDTH - margin * 2) / widest * 100,
           (HEIGHT - margin * 2) / (len(lines) * leading))

fill(0.96)
font(FONT_PATH, size)
y = HEIGHT - margin - size * 0.95
for line in lines:
    text(line, (margin, y))
    y -= size * leading
"#;

/// Two large letters with the family name and a hairline rule.
const DESIGNBOT_POSTER: &str = r#"use designbot::prelude::*;

fn main() {
    let (width, height) = (1600.0, 2048.0);
    let mut ctx = Canvas::new(width, height);
    let mut renderer = Renderer::new(width as u32, height as u32);
    renderer.load_font(FONT_PATH).expect("the open font");

    let margin = 96.0;
    let word = "Aa";
    // Fill the width with the word.
    let size = (width - margin * 2.0) / renderer.text_width(word, Some(FONT_FAMILY), 100.0, &[])
        * 100.0;

    ctx.background(Color::gray(10));
    ctx.fill(Color::gray(245)).font(FONT_FAMILY).text_align(TextAlign::Left);
    ctx.font_size(size).text(word, margin, height * 0.3);

    ctx.no_fill().stroke(Color::gray(120)).stroke_width(2.0);
    ctx.line(margin, height - margin - 72.0, width - margin, height - margin - 72.0);

    ctx.fill(Color::gray(245));
    ctx.font_size(56.0).text(FONT_FAMILY, margin, height - margin - 40.0);
    ctx.font_size(32.0).text("ABCDEFGHIJKLMNOPQRSTUVWXYZ 0123456789", margin, margin);

    renderer.render_to_png(&ctx, "specimen.png").unwrap();
}
"#;

const DRAWBOT_POSTER: &str = r#"WIDTH, HEIGHT = 1600, 2048
newPage(WIDTH, HEIGHT)

fill(0.04)
rect(0, 0, WIDTH, HEIGHT)

margin = 96
word = "Aa"
# Fill the width with the word.
font(FONT_PATH, 100)
size = (WIDTH - margin * 2) / textSize(word)[0] * 100

fill(0.96)
font(FONT_PATH, size)
text(word, (margin, HEIGHT * 0.3))

stroke(0.47)
strokeWidth(2)
line((margin, HEIGHT - margin - 72), (WIDTH - margin, HEIGHT - margin - 72))

stroke(None)
fill(0.96)
font(FONT_PATH, 56)
text(FONT_FAMILY, (margin, HEIGHT - margin - 40))
font(FONT_PATH, 32)
text("ABCDEFGHIJKLMNOPQRSTUVWXYZ 0123456789", (margin, margin))
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn designbot_cache_is_private_and_reuses_a_locked_path() {
        use std::os::unix::fs::PermissionsExt as _;

        let scratch = TemporaryDirectory::new("runebender-cache-test").unwrap();
        let (source, lock) = write_cached_script(scratch.path(), "first").unwrap();
        let directory = source.parent().unwrap();
        assert_eq!(
            directory.metadata().unwrap().permissions().mode() & 0o777,
            0o700
        );
        let competing_lock = File::options()
            .write(true)
            .open(directory.join("render.lock"))
            .unwrap();
        assert!(matches!(
            competing_lock.try_lock(),
            Err(fs::TryLockError::WouldBlock)
        ));
        assert_eq!(fs::read_to_string(&source).unwrap(), "first");
        drop(lock);
        let (next_source, _lock) = write_cached_script(scratch.path(), "second").unwrap();
        assert_eq!(next_source, source);
        assert_eq!(fs::read_to_string(&source).unwrap(), "second");
    }

    #[cfg(unix)]
    #[test]
    fn designbot_cache_rejects_symlinks_and_permissive_directories() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};

        let scratch = TemporaryDirectory::new("runebender-cache-test").unwrap();
        let outside = scratch.path().join("outside");
        create_private_directory(&outside).unwrap();
        let runebender = scratch.path().join("runebender");
        symlink(&outside, &runebender).unwrap();
        assert_eq!(
            write_cached_script(scratch.path(), "fixture")
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
        fs::remove_file(&runebender).unwrap();
        create_private_directory(&runebender).unwrap();
        let directory = runebender.join("designbot-specimen");
        symlink(&outside, &directory).unwrap();
        assert_eq!(
            write_cached_script(scratch.path(), "fixture")
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
        assert!(outside.read_dir().unwrap().next().is_none());
        fs::remove_file(&directory).unwrap();
        create_private_directory(&directory).unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            write_cached_script(scratch.path(), "fixture")
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
        assert!(directory.read_dir().unwrap().next().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn designbot_cache_never_writes_through_a_linked_source() {
        use std::os::unix::fs::symlink;

        let scratch = TemporaryDirectory::new("runebender-cache-test").unwrap();
        let directory = designbot_cache_directory(scratch.path()).unwrap();
        let target = scratch.path().join("untouched");
        fs::write(&target, "fixture").unwrap();
        symlink(&target, directory.join("specimen.rs")).unwrap();
        assert_eq!(
            write_cached_script(scratch.path(), "replacement")
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(fs::read_to_string(&target).unwrap(), "fixture");
    }

    #[test]
    fn language_names_round_trip_and_default_to_designbot() {
        assert_eq!(ScriptLanguage::from_name(None), ScriptLanguage::Designbot);
        assert_eq!(
            ScriptLanguage::from_name(Some("DrawBot")),
            ScriptLanguage::Drawbot
        );
        for language in [ScriptLanguage::Designbot, ScriptLanguage::Drawbot] {
            assert_eq!(ScriptLanguage::from_name(Some(language.name())), language);
            assert!(!language.starter().is_empty());
        }
    }

    #[test]
    fn scriptes_reject_empty_and_oversized_code() {
        let mut script = SpecimenScript {
            language: ScriptLanguage::Designbot,
            code: "  \n".into(),
        };
        assert!(script.validate().is_err());
        script.code = "x".repeat(MAX_SCRIPT_BYTES + 1);
        assert!(script.validate().is_err());
        script.code = DESIGNBOT_WATERFALL.into();
        assert!(script.validate().is_ok());
    }

    /// Renders each starter with the installed tools. Set `RUNEBENDER_SCRIPT_FONT` to a TTF.
    #[test]
    #[ignore = "needs the designbot and drawbot commands and a font"]
    fn starters_render_with_the_installed_tools() {
        let font = std::fs::read(std::env::var_os("RUNEBENDER_SCRIPT_FONT").expect("a TTF path"))
            .expect("the font reads");
        for example in EXAMPLES {
            for language in [ScriptLanguage::Designbot, ScriptLanguage::Drawbot] {
                let script = SpecimenScript {
                    language,
                    code: example.code(language).into(),
                };
                match render(&script, &font) {
                    Ok(rendered) => {
                        assert!(rendered.png.starts_with(b"\x89PNG"));
                        // RUNEBENDER_SCRIPT_OUT keeps the images for review.
                        if let Some(out) = std::env::var_os("RUNEBENDER_SCRIPT_OUT") {
                            let name = format!("{}-{}.png", example.title, language.name());
                            std::fs::write(Path::new(&out).join(name), &rendered.png)
                                .expect("the review image writes");
                        }
                    }
                    Err(error) => panic!("{} in {}: {error}", example.title, language.name()),
                }
            }
        }
    }

    #[test]
    fn preamble_strings_escape_paths_and_names() {
        assert_eq!(rust_string("a\"b\\c"), r#""a\"b\\c""#);
        assert_eq!(python_string("a\"b\\c"), r#""a\"b\\c""#);
    }
}
