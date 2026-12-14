// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The design system gate.
//!
//! Every color, shape, and interaction state in the window comes from the
//! design system: the theme files, then `src/application/design/`, then an
//! area override in `design/areas.rs`. This test reads all application
//! code outside `design/` and fails when it reaches past the system: a
//! face set by hand, a literal opacity, stroke, radius, or text size, a
//! stock button, or a theme role no theme defines.
//!
//! Older code that still does so is counted in [`BUDGET`]. A count may
//! only go down: when you remove a bypass, lower its number here; when
//! you would add one, use the design system instead. See
//! `src/application/design/mod.rs` for where each thing lives.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use syn::visit::{self, Visit};

/// Design-system violations in the syntax of one production module.
#[derive(Default)]
struct Controls {
    bypasses: Vec<(&'static str, String)>,
    roles: Vec<String>,
    class_focus: bool,
}

const RULES: &[(&str, &str)] = &[
    (
        "local face",
        "a ControlKind for a control, or a recipe for a surface",
    ),
    ("literal opacity", "a design::Alpha step"),
    ("literal stroke", "pal.stroke or pal.stroke_emphasis"),
    (
        "literal radius",
        "pal.control_radius, pal.corner_radius, or a ControlStyle",
    ),
    ("literal text size", "a typography size from the theme"),
    ("literal dimension", "a named layout metric"),
    ("literal color", "a theme token through the Palette"),
    ("stock button", "recipes::button with a ControlStyle"),
];

fn numeric(argument: Option<&syn::Expr>) -> bool {
    matches!(
        argument,
        Some(syn::Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Int(_) | syn::Lit::Float(_),
            ..
        }))
    )
}

/// Masonry accepts one property or a tuple of properties in `with_props`.
fn sets_background(arg: &syn::Expr) -> bool {
    match arg {
        syn::Expr::Tuple(tuple) => tuple.elems.iter().any(sets_background),
        syn::Expr::Call(call) => matches!(call.func.as_ref(), syn::Expr::Path(path)
            if path.path.segments.iter().rev().nth(1).is_some_and(|part| part.ident == "Background")),
        _ => false,
    }
}

/// A class selector may have other state modifiers before focus.
fn uses_selector_classes(expr: &syn::Expr) -> bool {
    match expr {
        syn::Expr::MethodCall(call) => uses_selector_classes(&call.receiver),
        syn::Expr::Call(call) => matches!(call.func.as_ref(), syn::Expr::Path(path)
            if path.path.segments.iter().rev().take(2).map(|part| &part.ident)
                .eq(["classes", "Selector"])),
        _ => false,
    }
}

fn test_only(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| {
        attr.path().is_ident("test")
            || (attr.path().is_ident("cfg")
                && attr.parse_args::<syn::Meta>().is_ok_and(|meta| {
                    meta.path().is_ident("test")
                        || matches!(meta, syn::Meta::List(list)
                if list.path.is_ident("all") && list.parse_args_with(
                    syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated
                ).is_ok_and(|items| items.iter().any(|item| item.path().is_ident("test"))))
                }))
    })
}

impl<'ast> Visit<'ast> for Controls {
    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        if !test_only(&item.attrs) {
            visit::visit_item_mod(self, item);
        }
    }

    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        if !test_only(&item.attrs) {
            visit::visit_item_fn(self, item);
        }
    }

    fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
        if !test_only(&item.attrs) {
            visit::visit_item_impl(self, item);
        }
    }

    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        if !test_only(&item.attrs) {
            visit::visit_impl_item_fn(self, item);
        }
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        let method = call.method.to_string();
        if method == "with_focused" && uses_selector_classes(&call.receiver) {
            self.class_focus = true;
        }
        let rule = match method.as_str() {
            "background_color" | "border_color" | "border_width" | "corner_radius" => {
                Some("local face")
            }
            "with_props" if call.args.iter().any(sets_background) => Some("local face"),
            "with_alpha" if numeric(call.args.first()) => Some("literal opacity"),
            "to_rounded_rect" if numeric(call.args.first()) => Some("literal radius"),
            "text_size" if numeric(call.args.first()) => Some("literal text size"),
            "role" => {
                if let Some(syn::Expr::Lit(syn::ExprLit {
                    lit: syn::Lit::Str(role),
                    ..
                })) = call.args.first()
                {
                    self.roles.push(role.value());
                }
                None
            }
            _ => None,
        };
        if let Some(rule) = rule {
            self.bypasses.push((rule, method));
        }
        visit::visit_expr_method_call(self, call);
    }

    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let syn::Expr::Path(func) = call.func.as_ref() {
            let mut path = func
                .path
                .segments
                .iter()
                .rev()
                .map(|part| part.ident.to_string());
            let name = path.next().unwrap_or_default();
            let owner = path.next().unwrap_or_default();
            let rule = match (owner.as_str(), name.as_str()) {
                ("Length", "px") | ("Dimensions", "fixed")
                    if call.args.iter().any(|arg| numeric(Some(arg))) =>
                {
                    Some("literal dimension")
                }
                ("Button", "new") => Some("stock button"),
                ("Stroke", "new") if numeric(call.args.first()) => Some("literal stroke"),
                ("Color", name) if name.starts_with("from_rgb") => Some("literal color"),
                ("view", "button") if path.next().as_deref() == Some("xilem") => {
                    Some("stock button")
                }
                _ => None,
            };
            if let Some(rule) = rule {
                self.bypasses.push((rule, format!("{owner}::{name}")));
            }
        }
        visit::visit_expr_call(self, call);
    }

    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        fn imported(tree: &syn::UseTree, prefix: &str) -> bool {
            match tree {
                syn::UseTree::Path(path) => {
                    imported(&path.tree, &format!("{prefix}{}::", path.ident))
                }
                syn::UseTree::Group(group) => group.items.iter().any(|item| imported(item, prefix)),
                syn::UseTree::Name(name) => {
                    prefix.ends_with("xilem::view::") && name.ident == "button"
                }
                syn::UseTree::Rename(rename) => {
                    rename.ident == "button"
                        && (prefix.ends_with("xilem::view::") || rename.rename == "xilem_button")
                }
                syn::UseTree::Glob(_) => false,
            }
        }
        if !test_only(&item.attrs) && imported(&item.tree, "") {
            self.bypasses.push(("stock button", "button import".into()));
        }
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        // Common view macros contain comma-separated Rust expressions.
        if let Ok(args) = mac.parse_body_with(
            syn::punctuated::Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated,
        ) {
            for expr in &args {
                self.visit_expr(expr);
            }
        }
    }
}

fn controls(source: &str) -> Controls {
    let mut controls = Controls::default();
    controls.visit_file(&syn::parse_file(source).expect("valid application module"));
    controls
}

#[test]
fn masonry_buttons_and_background_properties_are_counted() {
    let raw =
        controls("fn panel() { Button::new(label).with_props((gap, Background::Color(fill))); }");
    assert_eq!(
        raw.bypasses,
        [
            ("local face", "with_props".into()),
            ("stock button", "Button::new".into())
        ]
    );
}

#[test]
fn widget_focus_styles_are_shared_across_instances() {
    assert!(controls("fn style() { Selector::classes(&[FIELD]).with_focused(true); }").class_focus);
    for (file, source) in view_files() {
        assert!(
            !controls(&source).class_focus,
            "{file}: define focus on the shared control so every instance inherits it"
        );
    }
}

/// Bypasses that predate this gate, by file and rule. Shrink, never grow.
const BUDGET: &[(&str, &str, usize)] = &[
    ("views/modes/node_graph.rs", "literal dimension", 1),
    ("views/modes/specimen.rs", "literal dimension", 1),
    ("views/panels/core/graph.rs", "literal dimension", 1),
    // The native command picker constructs its panel and result list directly in Masonry.
    ("widgets/font/model_strip.rs", "literal dimension", 1),
    ("widgets/primitives/command_picker.rs", "local face", 1),
    ("widgets/primitives/command_picker.rs", "stock button", 1),
    ("widgets/primitives/drag_region.rs", "literal dimension", 1),
    // The editor canvas draws many overlays (selection, warnings,
    // kerning, metrics), each faded for its own reason. Name them as
    // `areas::editor` overrides rather than raising these numbers.
    (
        "views/modes/glyph_editor/ai_shapes.rs",
        "literal opacity",
        1,
    ),
    ("views/modes/glyph_editor/ai_shapes.rs", "literal stroke", 1),
    ("views/modes/glyph_editor/labels.rs", "literal opacity", 7),
    ("views/modes/glyph_editor/labels.rs", "literal stroke", 1),
    (
        "views/modes/glyph_editor/metrics_card.rs",
        "literal opacity",
        1,
    ),
    ("views/modes/glyph_editor/paint.rs", "literal opacity", 16),
    ("views/modes/glyph_editor/paint.rs", "literal stroke", 3),
    ("views/chrome.rs", "local face", 1),
    ("views/panels/core/graph.rs", "local face", 3),
    ("views/panels/core/preview.rs", "local face", 3),
    ("views/render.rs", "local face", 4),
];

fn application_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src/application")
}

/// Every Rust file of the application, relative to `src/application/`.
fn view_files() -> Vec<(String, String)> {
    let root = application_dir();
    let mut files = Vec::new();
    let mut stack = vec![root.clone()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).expect("view directory") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let name = path
                    .strip_prefix(&root)
                    .expect("under src/application")
                    .to_string_lossy()
                    .replace('\\', "/");
                files.push((name, fs::read_to_string(&path).expect("source")));
            }
        }
    }
    files.sort();
    files
}

fn bypasses() -> BTreeMap<(String, &'static str), Vec<String>> {
    let mut found: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for (name, source) in view_files() {
        if name.starts_with("design/") {
            continue;
        }
        for (rule, spelling) in controls(&source).bypasses {
            let remedy = RULES
                .iter()
                .find(|(key, _)| *key == rule)
                .expect("known rule")
                .1;
            found
                .entry((name.clone(), rule))
                .or_default()
                .push(format!("{name}: {spelling}: use {remedy}"));
        }
    }
    found
}

#[test]
fn the_view_layer_styles_only_through_the_design_system() {
    let found = bypasses();
    let budget: BTreeMap<(String, &str), usize> = BUDGET
        .iter()
        .map(|&(file, rule, count)| ((file.to_owned(), rule), count))
        .collect();
    let mut failures = Vec::new();
    for (key, lines) in &found {
        let allowed = budget.get(&(key.0.clone(), key.1)).copied().unwrap_or(0);
        if lines.len() > allowed {
            failures.push(format!(
                "{} {}: {} found, {allowed} allowed\n  {}",
                key.0,
                key.1,
                lines.len(),
                lines.join("\n  ")
            ));
        }
    }
    for (key, &allowed) in &budget {
        let count = found.get(&(key.0.clone(), key.1)).map_or(0, Vec::len);
        if count < allowed {
            failures.push(format!(
                "{} {}: down to {count} from {allowed}; lower its BUDGET entry to {count}",
                key.0, key.1
            ));
        }
    }
    let table: Vec<String> = found
        .iter()
        .map(|(key, lines)| format!("    (\"{}\", \"{}\", {}),", key.0, key.1, lines.len()))
        .collect();
    assert!(
        failures.is_empty(),
        "\n{}\n\nThe current counts, for reference:\n{}\n",
        failures.join("\n"),
        table.join("\n")
    );
}

#[test]
fn every_role_the_view_asks_for_resolves_in_each_builtin_theme() {
    use runebender::ui::theme::{BUILTIN_THEME_IDS, load_theme_checked};

    let themes: Vec<_> = BUILTIN_THEME_IDS
        .iter()
        .map(|id| load_theme_checked(id).expect("built-in theme resolves"))
        .collect();
    let mut failures = Vec::new();
    for (name, source) in view_files() {
        for role in controls(&source).roles {
            for theme in &themes {
                if !theme.roles.contains_key(&role) {
                    failures.push(format!(
                        "{name}: theme '{}' is missing role `{role}`",
                        theme.id
                    ));
                }
            }
        }
    }
    assert!(failures.is_empty(), "\n{}\n", failures.join("\n"));
}

#[test]
fn budget_entries_name_real_files_and_rules() {
    let root = application_dir();
    for (file, rule, _) in BUDGET {
        assert!(root.join(file).exists(), "{file} in BUDGET is gone");
        assert!(
            RULES.iter().any(|(name, _)| name == rule),
            "{rule} in BUDGET is not a rule"
        );
    }
}
