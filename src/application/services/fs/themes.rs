// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Local theme discovery for the application.
//!
//! Parsing and color resolution live in the font engine's `ui::theme`.
//! This module owns filesystem paths and the process-lifetime catalog.

use std::collections::HashMap;
use std::sync::OnceLock;

use runebender::ui::theme::{BUILTIN_THEME_IDS, Theme, load_theme_checked};

/// Built-in and installed themes, resolved once at application startup.
pub(crate) struct ThemeCatalog {
    themes: HashMap<String, Theme>,
    order: Vec<String>,
    #[cfg(not(target_arch = "wasm32"))]
    files: HashMap<String, std::path::PathBuf>,
    #[cfg(not(target_arch = "wasm32"))]
    edits: std::sync::RwLock<HashMap<String, (String, Theme)>>,
}

static CATALOG: OnceLock<ThemeCatalog> = OnceLock::new();

/// The process-lifetime catalog shared by the window and its workspaces.
pub(crate) fn catalog() -> &'static ThemeCatalog {
    CATALOG.get_or_init(ThemeCatalog::load)
}

impl ThemeCatalog {
    fn load() -> Self {
        let mut catalog = Self {
            themes: HashMap::new(),
            order: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            files: HashMap::new(),
            #[cfg(not(target_arch = "wasm32"))]
            edits: std::sync::RwLock::default(),
        };
        for id in BUILTIN_THEME_IDS {
            let theme = load_theme_checked(id).unwrap_or_else(|error| panic!("{error}"));
            catalog.insert(theme).expect("unique built-in theme");
            #[cfg(all(debug_assertions, not(target_arch = "wasm32")))]
            {
                let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("assets/themes/default")
                    .join(format!("{id}.theme.toml"));
                if path.is_file() {
                    catalog.files.insert((*id).to_owned(), path);
                }
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        catalog.discover_external();
        catalog
    }

    fn insert(&mut self, theme: Theme) -> Result<(), String> {
        let id = theme.id.clone();
        runebender::ui::theme::validate_theme_id(&id)?;
        if self.themes.contains_key(&id) {
            return Err(format!("theme id '{id}' is already installed"));
        }
        self.order.push(id.clone());
        self.themes.insert(id, theme);
        Ok(())
    }

    /// Resolve one installed theme by ID.
    pub(crate) fn get(&self, id: &str) -> Option<&Theme> {
        self.themes.get(id)
    }

    /// Resolve the last valid edit while keeping the process-lifetime menu ID.
    pub(crate) fn with_current<R>(
        &'static self,
        id: &str,
        resolve: impl FnOnce(&'static str, &Theme) -> R,
    ) -> Option<R> {
        let original = self.get(id)?;
        #[cfg(not(target_arch = "wasm32"))]
        if let Some((_, theme)) = self.edits.read().expect("theme edits lock").get(id) {
            return Some(resolve(&original.id, theme));
        }
        Some(resolve(&original.id, original))
    }

    /// IDs in menu and cycle order: built-ins first, then local themes.
    pub(crate) fn ids(&self) -> &[String] {
        &self.order
    }

    /// Read `RUNEBENDER_THEME` once, falling back to Gray with a useful message.
    pub(crate) fn initial_id(&'static self) -> &'static str {
        if let Ok(requested) = std::env::var("RUNEBENDER_THEME") {
            if let Some((id, _)) = self.themes.get_key_value(&requested) {
                return id;
            }
            tracing::warn!(
                theme = requested,
                "Unknown Runebender theme. Using Dark Gray."
            );
        }
        "dark-gray"
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn discover_external(&mut self) {
        use std::path::PathBuf;

        // In debug builds, bind the repository's built-in theme files on disk so edits
        // hot-reload live without recompiling Rust.
        #[cfg(debug_assertions)]
        {
            let repo_themes =
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/themes/default");
            if let Ok(entries) = std::fs::read_dir(&repo_themes) {
                for entry in entries.filter_map(Result::ok) {
                    let path = entry.path();
                    if path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| name.ends_with(".theme.toml"))
                        && let Ok(source) = read_theme(&path)
                        && let Ok(theme) = runebender::ui::theme::parse_theme(&source)
                    {
                        let id = theme.id.clone();
                        self.themes.insert(id.clone(), theme);
                        self.files.insert(id, path);
                    }
                }
            }
        }

        let config_root = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|root| !root.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")));
        if let Some(root) = config_root {
            self.load_path(&root.join("runebender").join("themes"));
        }
        if let Some(paths) = std::env::var_os("RUNEBENDER_THEME_PATH") {
            for path in std::env::split_paths(&paths) {
                self.load_path(&path);
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn load_path(&mut self, path: &std::path::Path) {
        if path.is_file() {
            self.load_file(path);
            return;
        }
        let Ok(entries) = std::fs::read_dir(path) else {
            return;
        };
        let mut files: Vec<_> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| {
                        name.ends_with(".theme.toml") || name.ends_with(".theme.json")
                    })
            })
            .collect();
        files.sort();
        for file in files {
            self.load_file(&file);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn load_file(&mut self, path: &std::path::Path) {
        let result = (|| {
            let source = read_theme(path)?;
            let theme = runebender::ui::theme::parse_theme(&source)?;
            let id = theme.id.clone();
            self.insert(theme)?;
            self.files.insert(id, path.to_owned());
            Ok::<_, String>(())
        })();
        if let Err(error) = result {
            tracing::warn!(theme_path = %path.display(), %error, "Could not load theme");
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn read_theme(path: &std::path::Path) -> Result<String, String> {
    let metadata = std::fs::metadata(path).map_err(|error| error.to_string())?;
    if metadata.len() > 1024 * 1024 {
        return Err("theme file exceeds 1 MiB".to_owned());
    }
    std::fs::read_to_string(path).map_err(|error| error.to_string())
}

#[cfg(not(target_arch = "wasm32"))]
impl ThemeCatalog {
    fn reload(&self, id: &str, path: &std::path::Path) -> Result<bool, String> {
        let source = read_theme(path)?;
        let mut edits = self.edits.write().expect("theme edits lock");
        if edits
            .get(id)
            .is_some_and(|(previous, _)| *previous == source)
        {
            return Ok(false);
        }
        let theme = runebender::ui::theme::parse_theme(&source)?;
        if theme.id != id {
            return Err(format!("expected theme ID '{id}', found '{}'", theme.id));
        }
        edits.insert(id.to_owned(), (source, theme));
        Ok(true)
    }

    /// Watch parent directories so atomic saves and edits to symlink targets both trigger reloads.
    pub(crate) fn watch(
        &'static self,
        changed: impl Fn(&'static str) + Send + 'static,
    ) -> Option<notify::RecommendedWatcher> {
        use notify::{EventKind, RecursiveMode, Watcher as _};
        use std::collections::BTreeSet;
        let mut paths = Vec::new();
        let mut parents = BTreeSet::new();
        for (id, file) in &self.files {
            let absolute = std::path::absolute(file).ok()?;
            let Some(name) = absolute.file_name() else {
                continue;
            };
            let Some(parent) = absolute.parent().and_then(|p| p.canonicalize().ok()) else {
                continue;
            };
            let path = parent.join(name);
            let target = path.canonicalize().unwrap_or_else(|_| path.clone());
            parents.insert(parent);
            if let Some(target_parent) = target.parent() {
                parents.insert(target_parent.to_owned());
            }
            paths.push((id.as_str(), path, target));
        }
        if paths.is_empty() {
            return None;
        }
        let mut watcher =
            notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                let Ok(event) = event else {
                    return;
                };
                if matches!(event.kind, EventKind::Access(_)) {
                    return;
                }
                for (id, path, target) in &paths {
                    if event.need_rescan() || event.paths.iter().any(|p| p == path || p == target) {
                        match self.reload(id, path) {
                            Ok(true) => changed(id),
                            Ok(false) => {}
                            Err(error) => {
                                tracing::warn!(theme = id, %error, "Keeping previous theme");
                            }
                        }
                    }
                }
            })
            .map_err(|error| tracing::warn!(%error, "Could not watch themes"))
            .ok()?;
        for parent in parents {
            if let Err(error) = watcher.watch(&parent, RecursiveMode::NonRecursive) {
                tracing::warn!(theme_dir = %parent.display(), %error, "Could not watch themes");
            }
        }
        Some(watcher)
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn installed_theme_survives_an_invalid_edit_and_reloads_an_atomic_save() {
        static TEST_CATALOG: OnceLock<ThemeCatalog> = OnceLock::new();
        let directory = tempfile::tempdir().expect("theme directory");
        let path = directory.path().join("custom.theme.toml");
        let source = runebender::ui::theme::builtin_theme_source("gray")
            .expect("Gray")
            .replace("id = \"gray\"", "id = \"reload-test\"");
        std::fs::write(&path, &source).expect("initial theme");
        let catalog = TEST_CATALOG.get_or_init(|| {
            let mut catalog = ThemeCatalog::load();
            catalog.files.clear();
            catalog.load_file(&path);
            catalog
        });
        let (send, receive) = std::sync::mpsc::channel();
        let _watcher = catalog
            .watch(move |id| {
                let _ = send.send(id);
            })
            .expect("file watcher");
        std::fs::write(&path, "invalid data").expect("invalid edit");
        assert!(catalog.reload("reload-test", &path).is_err());
        let panel = |_: &str, theme: &Theme| theme.surface("panel");
        let original = catalog
            .with_current("reload-test", panel)
            .expect("original");
        let temporary = directory.path().join("replacement");
        std::fs::write(
            &temporary,
            source.replace("panel = \"baseUi.07\"", "panel = \"baseUi.09\""),
        )
        .expect("new theme");
        std::fs::rename(temporary, &path).expect("atomic replacement");
        assert_eq!(
            receive
                .recv_timeout(std::time::Duration::from_secs(8))
                .expect("theme notification"),
            "reload-test"
        );
        assert_ne!(
            catalog
                .with_current("reload-test", panel)
                .expect("new palette"),
            original
        );
    }
}
