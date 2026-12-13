// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The panel language gate.
//!
//! Parse each panel's Rust syntax and resolve renamed imports before counting raw
//! widget construction, spacing, and sizing.
//! The legacy counts in [`BUDGET`] decrease as panels adopt row recipes.
//! A new panel starts with a budget of zero.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use syn::visit::{self, Visit};

/// Raw view calls in each panel module that predates `recipes::rows`.
const BUDGET: &[(&str, usize)] = &[
    ("tools/chat.rs", 32),
    ("core/graph.rs", 34),
    ("core/info.rs", 2),
    ("tools/label.rs", 5),
    ("core/preview.rs", 5),
    ("core/tabs.rs", 11),
];

/// Resolve renamed constructors before examining call sites, including calls in view lists.
#[derive(Default)]
struct Vocabulary {
    imports: BTreeMap<String, Vec<String>>,
    found: Vec<String>,
}

fn collect_imports(
    tree: &syn::UseTree,
    prefix: &[String],
    imports: &mut BTreeMap<String, Vec<String>>,
) {
    match tree {
        syn::UseTree::Name(name) => {
            let name = name.ident.to_string();
            let mut path = prefix.to_vec();
            if name == "self" {
                let module = path.last().expect("parent of self").clone();
                imports.insert(module, path);
            } else {
                path.push(name.clone());
                imports.insert(name, path);
            }
        }
        syn::UseTree::Rename(rename) => {
            let mut path = prefix.to_vec();
            if rename.ident != "self" {
                path.push(rename.ident.to_string());
            }
            imports.insert(rename.rename.to_string(), path);
        }
        syn::UseTree::Path(path) => {
            let mut prefix = prefix.to_vec();
            prefix.push(path.ident.to_string());
            collect_imports(&path.tree, &prefix, imports);
        }
        syn::UseTree::Group(group) => {
            for item in &group.items {
                collect_imports(item, prefix, imports);
            }
        }
        syn::UseTree::Glob(_) => {}
    }
}

impl Vocabulary {
    fn resolve(&self, path: &syn::Path) -> Vec<String> {
        let mut segments: Vec<_> = path
            .segments
            .iter()
            .map(|segment| segment.ident.to_string())
            .collect();
        if path.leading_colon.is_none() {
            // Imports can themselves start with an alias. Bound the lookup because
            // different Rust scopes can reuse the same alias in this syntax-only check.
            for _ in 0..self.imports.len() {
                let Some(import) = self.imports.get(&segments[0]) else {
                    break;
                };
                if import.first() == segments.first() {
                    break;
                }
                drop(segments.splice(..1, import.iter().cloned()));
            }
        }
        segments
    }
}

impl<'ast> Visit<'ast> for Vocabulary {
    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let syn::Expr::Path(expr) = call.func.as_ref() {
            let path = self.resolve(&expr.path);
            let (name, owner) = path.split_last().expect("path segment");
            if matches!(
                name.as_str(),
                "label"
                    | "column"
                    | "row"
                    | "flex_col"
                    | "flex_row"
                    | "sized_box"
                    | "canvas"
                    | "keyed_canvas"
                    | "text_input"
                    | "button"
                    | "toggle"
                    | "prose"
                    | "prose_muted"
                    | "panel_group"
            ) || (matches!(
                name.as_str(),
                "grid" | "grid_item" | "zstack" | "zstack_item"
            ) && owner == ["xilem", "view"])
                || (matches!(
                    name.as_str(),
                    "section" | "section_with_header_height" | "panel_section"
                ) && owner.ends_with(&["design".into(), "recipes".into()]))
                || (matches!(
                    name.as_str(),
                    "padding" | "gap" | "dims" | "width" | "height"
                ) && owner == ["xilem", "style", "Style"])
                || (name == "px" && owner.last().is_some_and(|segment| segment == "Length"))
            {
                self.found.push(name.clone());
            }
        }
        visit::visit_expr_call(self, call);
    }

    fn visit_expr_path(&mut self, expr: &'ast syn::ExprPath) {
        if self
            .resolve(&expr.path)
            .iter()
            .any(|segment| segment == "FlexSpacer")
        {
            self.found.push("FlexSpacer".into());
        }
        visit::visit_expr_path(self, expr);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        let name = call.method.to_string();
        if matches!(name.as_str(), "padding" | "gap" | "dims" | "boxed")
            || (matches!(name.as_str(), "width" | "height") && !call.args.is_empty())
        {
            self.found.push(name);
        }
        visit::visit_expr_method_call(self, call);
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        if let Ok(items) = mac.parse_body_with(
            syn::punctuated::Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated,
        ) {
            for item in items {
                self.visit_expr(&item);
            }
        }
    }
}

fn raw_views(source: &str) -> Vec<String> {
    let mut file = syn::parse_file(source).expect("valid panel module");
    // Test harness layout belongs to the fixture, outside the production panel budget.
    file.items.retain(|item| {
        !matches!(item, syn::Item::Mod(module)
        if module.attrs.iter().any(|attr| attr.path().is_ident("cfg")
            && attr.parse_args::<syn::Ident>().is_ok_and(|condition| condition == "test")))
    });
    let mut visitor = Vocabulary::default();
    struct Imports<'a>(&'a mut BTreeMap<String, Vec<String>>);
    impl<'ast> Visit<'ast> for Imports<'_> {
        fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
            collect_imports(&item.tree, &[], self.0);
        }
    }
    Imports(&mut visitor.imports).visit_file(&file);
    visitor.visit_file(&file);
    visitor.found
}

#[test]
fn renamed_constructors_and_geometry_are_counted() {
    let raw = raw_views(
        "use kit::{column as stack, Length as L}; fn panel() { vec![stack(()).gap(L::px(14.0))]; }",
    );
    assert_eq!(raw, ["gap", "column", "px"]);
}

#[test]
fn layout_constructors_are_distinguished_from_panel_and_domain_functions() {
    let raw = raw_views(
        r#"
        use crate::application::design::recipes::{self as recipe, panel_section as legacy};
        use crate::application::views::modes::glyph_grid::grid;
        use recipe::section_with_header_height as legacy_header;
        use xilem::view::{self as widgets, grid as layout_grid};

        fn panel() {
            grid();
            layout_grid();
            widgets::zstack();
            super::live_proof::section();
            recipe::section_of().mount();
            recipe::section();
            legacy().mount();
            legacy_header();
        }
        "#,
    );
    assert_eq!(
        raw,
        [
            "grid",
            "zstack",
            "section",
            "panel_section",
            "section_with_header_height"
        ]
    );
}

#[test]
fn sizing_methods_are_counted_but_geometry_queries_are_allowed() {
    let raw = raw_views(
        r#"
        use xilem::style::Style as Styling;
        use xilem::view::sized_box as box_view;

        fn panel() {
            let side = bounds.width().min(bounds.height());
            box_view(view).width(side).height(side);
            Styling::width(other, side);
        }
        "#,
    );
    assert_eq!(raw, ["height", "width", "sized_box", "width"]);
}

fn panels_dir() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src/application/views/panels")
}

#[test]
fn panels_are_built_from_the_row_vocabulary() {
    let budget: BTreeMap<&str, usize> = BUDGET.iter().copied().collect();
    let mut failures = Vec::new();
    let root = panels_dir();
    let mut files = vec![root.clone()];
    while let Some(path) = files.pop() {
        if path.is_dir() {
            files.extend(
                fs::read_dir(&path)
                    .expect("panel directory")
                    .map(|entry| entry.expect("entry").path()),
            );
            continue;
        }
        if path.extension().is_none_or(|ext| ext != "rs") {
            continue;
        }
        let name = path
            .strip_prefix(&root)
            .expect("path under panels")
            .to_string_lossy()
            .replace('\\', "/");
        let source = fs::read_to_string(&path).expect("panel source");
        let found = raw_views(&source);
        let allowed = budget.get(name.as_str()).copied().unwrap_or(0);
        if found.len() > allowed {
            failures.push(format!(
                "{name}: {} raw view calls, {allowed} allowed; build these from recipes::Row \
                 (see src/application/design/recipes/rows.rs):\n{}",
                found.len(),
                found.join("\n")
            ));
        } else if found.len() < allowed {
            failures.push(format!(
                "{name}: down to {} raw view calls from {allowed}; lower its BUDGET entry to {}",
                found.len(),
                found.len()
            ));
        }
    }
    assert!(failures.is_empty(), "\n{}\n", failures.join("\n"));
}

#[test]
fn budgeted_panels_still_exist() {
    for (name, _) in BUDGET {
        assert!(
            panels_dir().join(name).exists(),
            "{name} has a BUDGET entry but is gone; remove the entry"
        );
    }
}

#[test]
fn nothing_in_the_view_uppercases_text() {
    let view = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/application/views");
    let mut stack = vec![view];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).expect("view directory") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let source = fs::read_to_string(&path).expect("view source");
                assert!(
                    !source.contains("to_uppercase") && !source.contains("to_ascii_uppercase"),
                    "{}: captions and titles are title case, never all caps",
                    path.display()
                );
            }
        }
    }
}
