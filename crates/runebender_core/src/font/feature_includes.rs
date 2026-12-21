// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Capture project-local OpenType feature sources before handing a snapshot to fontc.

use std::cell::{OnceCell, RefCell};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read as _};
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use fea_rs::parse::{SourceLoadError, SourceResolver};

use super::project::Project;

/// The include directive `features.fea` uses for Runebender-generated mark lookups.
pub const GENERATED_INCLUDE_LINE: &str = "include(features.generated.fea);";

const MAX_DEPTH: usize = 16;
const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_INCLUDES: usize = 4096;

pub(super) struct CapturedFeatures {
    pub text: String,
    pub files: BTreeMap<PathBuf, Arc<str>>,
}

/// A parsed feature tree with project-confined `include(...)` resolution.
pub(crate) struct ParsedFeatureSource {
    pub(crate) tree: fea_rs::ParseTree,
    pub(crate) diagnostics: fea_rs::DiagnosticSet,
    pub(crate) file_names: BTreeMap<PathBuf, String>,
    pub(crate) include_error: Option<String>,
}

/// Read an optional Babelfont package feature file and inline its package-local includes.
pub(crate) fn package_feature_text(root: &Path) -> Result<String, String> {
    let dirs = Directories::new(root, root)?;
    let path = match dirs.target(&dirs.source, Path::new("features.fea")) {
        Ok(path) => path,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(String::new()),
        Err(error) => return Err(error.to_string()),
    };
    let file = dirs.open(&path).map_err(|error| error.to_string())?;
    if !file
        .metadata()
        .map_err(|error| error.to_string())?
        .is_file()
    {
        return Err("features.fea must be a regular file".into());
    }
    let mut text = String::new();
    file.take(MAX_BYTES as u64 + 1)
        .read_to_string(&mut text)
        .map_err(|error| error.to_string())?;
    Ok(capture(root, root, &text, &BTreeMap::new())?.text)
}

impl Project {
    /// Resolve the include directives in a source's in-memory feature text.
    pub(crate) fn resolved_feature_text(
        &self,
        source: &Path,
        text: &str,
    ) -> Result<String, String> {
        Ok(self.capture_features(source, text)?.text)
    }

    pub(super) fn capture_features(
        &self,
        source: &Path,
        text: &str,
    ) -> Result<CapturedFeatures, String> {
        let (root, include_source) = self.feature_include_roots(source);
        capture(root, include_source, text, &self.bundled_feature_includes)
    }

    /// Parse an in-memory feature draft with project-confined `include(...)` resolution.
    pub(crate) fn parse_feature_source(
        &self,
        source: Option<&Path>,
        text: &str,
        glyph_map: Option<&fea_rs::GlyphMap>,
    ) -> Result<ParsedFeatureSource, String> {
        if text.len() > MAX_BYTES {
            return Err("feature source exceeds the byte limit".into());
        }
        let Some(source) = source else {
            let root_text: Arc<str> = Arc::from(text);
            let resolver = move |path: &Path| {
                if path == Path::new("0") {
                    Ok(root_text.clone())
                } else {
                    Err(SourceLoadError::new(
                        path.to_path_buf(),
                        "feature includes require a source path",
                    ))
                }
            };
            let (tree, diagnostics) =
                fea_rs::parse::parse_root("0".into(), glyph_map, Box::new(resolver))
                    .map_err(|error| error.to_string())?;
            let mut file_names = BTreeMap::new();
            file_names.insert(PathBuf::from("0"), "features.fea".to_owned());
            return Ok(ParsedFeatureSource {
                tree,
                diagnostics,
                file_names,
                include_error: None,
            });
        };
        let (root, include_source) = self.feature_include_roots(source);
        parse_confined(
            root,
            include_source,
            text,
            glyph_map,
            &self.bundled_feature_includes,
        )
    }

    fn feature_include_roots<'a>(&'a self, source: &'a Path) -> (&'a Path, &'a Path) {
        // A standalone UFO is its own project root.
        // A Designspace can share feature files among its UFOs.
        // A foreign source resolves relative includes from its original directory (and any
        // bundled feature files are resolved first in memory via `bundled_feature_includes`).
        let foreign = self.foreign_source();
        let root = if let Some(foreign) = foreign {
            if foreign.path.is_dir() {
                Some(foreign.path.as_path())
            } else {
                foreign.path.parent()
            }
        } else if self.document_designspace().is_some() {
            self.export_source.as_deref().unwrap_or(source).parent()
        } else {
            Some(source)
        };
        let include_source = foreign
            .map(|foreign| foreign.path.as_path())
            .unwrap_or(source);
        (root.unwrap_or(include_source), include_source)
    }
}

fn capture(
    root: &Path,
    source: &Path,
    text: &str,
    bundled: &BTreeMap<PathBuf, Arc<str>>,
) -> Result<CapturedFeatures, String> {
    if text.len() > MAX_BYTES {
        return Err("feature source exceeds the byte limit".into());
    }
    if !text.contains("include") {
        return Ok(CapturedFeatures {
            text: text.to_owned(),
            files: BTreeMap::new(),
        });
    }
    let state = Rc::new(RefCell::new(Reads {
        inputs: vec![Input {
            path: PathBuf::from("features.fea"),
            display_name: "features.fea".to_owned(),
            parent: None,
            text: Arc::from(text),
        }],
        files: BTreeMap::new(),
        remaining: MAX_BYTES - text.len(),
        attempts: 0,
        error: None,
        last_error: None,
    }));
    let resolver = ConfinedResolver {
        root: root.to_owned(),
        source: source.to_owned(),
        bundled: bundled.clone(),
        directories: OnceCell::new(),
        state: state.clone(),
    };
    let (tree, _diagnostics) = fea_rs::parse::parse_root("0".into(), None, Box::new(resolver))
        .map_err(|error| error.to_string())?;
    let mut state = state.borrow_mut();
    if let Some(error) = state.error.take() {
        return Err(format!("could not resolve feature include: {error}"));
    }
    // Malformed draft text can still be saved.
    // Compilation reports syntax errors with fontc's glyph map and filesystem access disabled.
    Ok(CapturedFeatures {
        text: tree
            .root()
            .iter_tokens()
            .map(|token| token.as_str())
            .collect(),
        files: std::mem::take(&mut state.files),
    })
}

fn parse_confined(
    root: &Path,
    source: &Path,
    text: &str,
    glyph_map: Option<&fea_rs::GlyphMap>,
    bundled: &BTreeMap<PathBuf, Arc<str>>,
) -> Result<ParsedFeatureSource, String> {
    let state = Rc::new(RefCell::new(Reads {
        inputs: vec![Input {
            path: PathBuf::from("features.fea"),
            display_name: "features.fea".to_owned(),
            parent: None,
            text: Arc::from(text),
        }],
        files: BTreeMap::new(),
        remaining: MAX_BYTES - text.len(),
        attempts: 0,
        error: None,
        last_error: None,
    }));
    let resolver = ConfinedResolver {
        root: root.to_owned(),
        source: source.to_owned(),
        bundled: bundled.clone(),
        directories: OnceCell::new(),
        state: state.clone(),
    };
    let (tree, diagnostics) = fea_rs::parse::parse_root("0".into(), glyph_map, Box::new(resolver))
        .map_err(|error| error.to_string())?;
    let mut state = state.borrow_mut();
    let file_names = state
        .inputs
        .iter()
        .enumerate()
        .map(|(id, input)| (PathBuf::from(id.to_string()), input.display_name.clone()))
        .collect();
    Ok(ParsedFeatureSource {
        tree,
        diagnostics,
        file_names,
        include_error: state.error.take(),
    })
}

struct Input {
    path: PathBuf,
    display_name: String,
    parent: Option<usize>,
    text: Arc<str>,
}

struct Reads {
    inputs: Vec<Input>,
    files: BTreeMap<PathBuf, Arc<str>>,
    remaining: usize,
    attempts: usize,
    error: Option<String>,
    last_error: Option<String>,
}

struct ConfinedResolver {
    root: PathBuf,
    source: PathBuf,
    bundled: BTreeMap<PathBuf, Arc<str>>,
    directories: OnceCell<Result<Directories, String>>,
    state: Rc<RefCell<Reads>>,
}

fn normalize_relative_path(base: Option<&Path>, raw: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    if let Some(base) = base {
        for component in base.components() {
            if let Component::Normal(part) = component {
                out.push(part);
            }
        }
    }
    for component in raw.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(part) => out.push(part),
            Component::ParentDir => {
                if !out.pop() {
                    return None;
                }
            }
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

impl ConfinedResolver {
    fn resolve_bundled(
        &self,
        state: &Reads,
        raw: &Path,
        parent: usize,
    ) -> Option<(PathBuf, Arc<str>)> {
        if self.bundled.is_empty() {
            return None;
        }
        let mut candidates = Vec::new();
        if let Some(norm) = normalize_relative_path(None, raw) {
            if let Ok(stripped) = norm.strip_prefix("features") {
                candidates.push(stripped.to_path_buf());
            }
            candidates.push(norm.clone());
            candidates.push(Path::new("features").join(&norm));
        }
        if parent != 0
            && let Some(parent_dir) = state.inputs[parent].path.parent()
            && let Some(norm) = normalize_relative_path(Some(parent_dir), raw)
        {
            candidates.push(norm);
        }
        for candidate in candidates {
            if let Some(text) = self.bundled.get(&candidate) {
                return Some((candidate, Arc::clone(text)));
            }
        }
        None
    }

    fn include(&self, state: &mut Reads, raw: &Path, parent: usize) -> Result<usize, String> {
        state.attempts += 1;
        if state.attempts > MAX_INCLUDES || state.inputs.len() > MAX_INCLUDES {
            return Err("include count limit exceeded".into());
        }
        if raw.as_os_str().is_empty()
            || raw.has_root()
            || matches!(raw.components().next(), Some(Component::Prefix(_)))
        {
            return Err("expected a relative feature include path".into());
        }
        if let Some((path, text)) = self.resolve_bundled(state, raw, parent) {
            let mut ancestor = Some(parent);
            let mut depth = 0;
            while let Some(index) = ancestor {
                depth += 1;
                if depth > MAX_DEPTH {
                    return Err("include depth limit exceeded".into());
                }
                if state.inputs[index].path == path {
                    return Err("cyclical feature include".into());
                }
                ancestor = state.inputs[index].parent;
            }
            state.remaining = state
                .remaining
                .checked_sub(text.len())
                .ok_or("feature include byte limit exceeded")?;
            let id = state.inputs.len();
            state.inputs.push(Input {
                path,
                display_name: raw.to_string_lossy().into_owned(),
                parent: Some(parent),
                text,
            });
            return Ok(id);
        }
        let dirs = self
            .directories
            .get_or_init(|| Directories::new(&self.root, &self.source))
            .as_ref()
            .map_err(Clone::clone)?;
        let parent_dir = if parent == 0 {
            &dirs.source
        } else {
            state.inputs[parent]
                .path
                .parent()
                .expect("resolved file has a parent")
        };
        let mut result = dirs.target(&dirs.source, raw);
        if parent_dir != dirs.source
            && result.as_ref().is_err_and(|error| {
                matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
                )
            })
        {
            result = dirs.target(parent_dir, raw);
        }
        let path = result.map_err(|error| error.to_string())?;
        let mut ancestor = Some(parent);
        let mut depth = 0;
        while let Some(index) = ancestor {
            depth += 1;
            if depth > MAX_DEPTH {
                return Err("include depth limit exceeded".into());
            }
            if (index == 0 && path == dirs.source.join("features.fea"))
                || state.inputs[index].path == path
            {
                return Err("cyclical feature include".into());
            }
            ancestor = state.inputs[index].parent;
        }

        let text = if let Some(text) = state.files.get(&path) {
            Arc::clone(text)
        } else {
            let file = dirs.open(&path).map_err(|error| error.to_string())?;
            if !file
                .metadata()
                .map_err(|error| error.to_string())?
                .is_file()
            {
                return Err("feature include must be a regular file".into());
            }
            let mut text = String::new();
            file.take(state.remaining as u64 + 1)
                .read_to_string(&mut text)
                .map_err(|error| error.to_string())?;
            let text: Arc<str> = text.into();
            state.files.insert(path.clone(), text.clone());
            text
        };
        // Charge repeated references too, because fea-rs expands each one in the output tree.
        state.remaining = state
            .remaining
            .checked_sub(text.len())
            .ok_or("feature include byte limit exceeded")?;
        let id = state.inputs.len();
        state.inputs.push(Input {
            path,
            display_name: raw.to_string_lossy().into_owned(),
            parent: Some(parent),
            text,
        });
        Ok(id)
    }
}

impl SourceResolver for ConfinedResolver {
    fn resolve_raw_path(&self, path: &Path, included_from: Option<&Path>) -> PathBuf {
        let Some(parent) = included_from else {
            return path.to_owned();
        };
        let mut state = self.state.borrow_mut();
        // The parser only receives occurrence IDs issued by this resolver.
        // Separate IDs preserve the depth and expanded byte cost of every branch.
        let parent = input_id(parent).expect("parser retained the include occurrence ID");
        match self.include(&mut state, path, parent) {
            Ok(id) => {
                state.last_error = None;
                id.to_string().into()
            }
            Err(error) => {
                if state.error.is_none() {
                    state.error = Some(error.clone());
                }
                state.last_error = Some(error);
                PathBuf::new()
            }
        }
    }

    fn get_contents(&self, path: &Path) -> Result<Arc<str>, SourceLoadError> {
        let state = self.state.borrow();
        input_id(path)
            .and_then(|id| state.inputs.get(id).map(|input| input.text.clone()))
            .ok_or_else(|| {
                let reason = state
                    .last_error
                    .as_deref()
                    .unwrap_or("feature include rejected");
                SourceLoadError::new(path.to_owned(), reason)
            })
    }
}

fn input_id(path: &Path) -> Option<usize> {
    path.to_str()?.parse().ok()
}

struct Directories {
    root: PathBuf,
    source: PathBuf,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    handle: File,
}

impl Directories {
    fn new(root: &Path, source: &Path) -> Result<Self, String> {
        let root = std::path::absolute(if root.as_os_str().is_empty() {
            Path::new(".")
        } else {
            root
        })
        .map_err(|error| error.to_string())?;
        let source = std::path::absolute(source).map_err(|error| error.to_string())?;
        if fs::symlink_metadata(&root)
            .map_err(|error| error.to_string())?
            .file_type()
            .is_symlink()
        {
            return Err("symlinked feature project root".into());
        }
        let canonical_root = fs::canonicalize(&root).map_err(|error| error.to_string())?;
        let relative = source
            .strip_prefix(&root)
            .or_else(|_| source.strip_prefix(&canonical_root))
            .map_err(|_| "source UFO is outside the feature project root")?;
        let root = canonical_root;
        let source = checked_path(&root, &root, relative).map_err(|error| error.to_string())?;
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let handle = {
            use rustix::fs::{Mode, OFlags, open};
            open(
                &root,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map(File::from)
            .map_err(|error| error.to_string())?
        };
        Ok(Self {
            root,
            source,
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            handle,
        })
    }

    fn target(&self, base: &Path, raw: &Path) -> io::Result<PathBuf> {
        checked_path(&self.root, base, raw)
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn open(&self, path: &Path) -> io::Result<File> {
        use rustix::fs::{Mode, OFlags, openat};
        let relative = path.strip_prefix(&self.root).map_err(io::Error::other)?;
        let mut dir = self.handle.try_clone()?;
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        for part in relative
            .parent()
            .ok_or_else(|| io::Error::other("expected feature file"))?
        {
            dir = openat(&dir, part, flags | OFlags::DIRECTORY, Mode::empty())?.into();
        }
        let name = relative
            .file_name()
            .ok_or_else(|| io::Error::other("expected feature filename"))?;
        Ok(openat(dir, name, flags | OFlags::NONBLOCK, Mode::empty())?.into())
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    fn open(&self, path: &Path) -> io::Result<File> {
        File::open(path)
    }
}

fn checked_path(root: &Path, base: &Path, raw: &Path) -> io::Result<PathBuf> {
    let mut path = base.to_owned();
    for component in raw.components() {
        match component {
            Component::Normal(part) => {
                path.push(part);
                if fs::symlink_metadata(&path)?.file_type().is_symlink() {
                    return Err(io::Error::other("symlinked feature include path"));
                }
            }
            Component::CurDir => {}
            Component::ParentDir if path != root => {
                path.pop();
            }
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "feature include escapes the project root",
                ));
            }
        }
    }
    let canonical = fs::canonicalize(path)?;
    if !canonical.starts_with(root) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "feature include escapes the project root",
        ));
    }
    Ok(canonical)
}
