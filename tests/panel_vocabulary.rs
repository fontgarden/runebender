// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The panel language gate.
//!
//! A panel module describes its section in `recipes::rows` and nothing
//! else. This test reads the panel sources and counts the lines that
//! reach past the vocabulary to a bare label, column, or button.
//! A module written before the vocabulary has its count in [`BUDGET`].
//! A count may only go down: when you remove a raw call, lower its number
//! here; a module that is not listed may make none.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use syn::visit::{self, Visit};

/// Raw view calls in each panel module that predates `recipes::rows`.
const BUDGET: &[(&str, usize)] = &[
    ("chat.rs", 35),
    ("editor_info.rs", 68),
    ("graph.rs", 37),
    ("image.rs", 19),
    ("info.rs", 34),
    ("label.rs", 5),
    ("metaballs.rs", 11),
    ("neural.rs", 8),
    ("preview.rs", 5),
    ("scripts.rs", 34),
    ("sections.rs", 82),
    ("sketch.rs", 22),
    ("tabs.rs", 96),
];

/// Resolve renamed constructors before examining call sites, including calls in view lists.
#[derive(Default)]
struct Vocabulary {
    aliases: BTreeMap<String, String>,
    found: Vec<String>,
}

fn collect_aliases(tree: &syn::UseTree, aliases: &mut BTreeMap<String, String>) {
    match tree {
        syn::UseTree::Rename(rename) => {
            aliases.insert(rename.rename.to_string(), rename.ident.to_string());
        }
        syn::UseTree::Path(path) => collect_aliases(&path.tree, aliases),
        syn::UseTree::Group(group) => {
            for item in &group.items {
                collect_aliases(item, aliases);
            }
        }
        _ => {}
    }
}

impl<'ast> Visit<'ast> for Vocabulary {
    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let syn::Expr::Path(expr) = call.func.as_ref() {
            let mut path = expr.path.segments.iter().rev();
            let name = path.next().expect("path segment").ident.to_string();
            let name = self.aliases.get(&name).unwrap_or(&name);
            let owner = path.next().map(|s| s.ident.to_string());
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
            ) || name == "px"
                && owner
                    .as_ref()
                    .is_some_and(|o| self.aliases.get(o).unwrap_or(o) == "Length")
            {
                self.found.push(name.clone());
            }
        }
        visit::visit_expr_call(self, call);
    }

    fn visit_expr_path(&mut self, expr: &'ast syn::ExprPath) {
        if expr.path.segments.iter().any(|s| {
            let name = s.ident.to_string();
            self.aliases.get(&name).unwrap_or(&name) == "FlexSpacer"
        }) {
            self.found.push("FlexSpacer".into());
        }
        visit::visit_expr_path(self, expr);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        let name = call.method.to_string();
        if matches!(name.as_str(), "padding" | "gap" | "dims" | "boxed") {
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
    let file = syn::parse_file(source).expect("valid panel module");
    let mut visitor = Vocabulary::default();
    struct Imports<'a>(&'a mut BTreeMap<String, String>);
    impl<'ast> Visit<'ast> for Imports<'_> {
        fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
            collect_aliases(&item.tree, self.0);
        }
    }
    Imports(&mut visitor.aliases).visit_file(&file);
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

fn panels_dir() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src/application/view/panels")
}

#[test]
fn panels_are_built_from_the_row_vocabulary() {
    let budget: BTreeMap<&str, usize> = BUDGET.iter().copied().collect();
    let mut failures = Vec::new();
    for entry in fs::read_dir(panels_dir()).expect("panels directory") {
        let path = entry.expect("entry").path();
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if !name.ends_with(".rs") || name == "mod.rs" {
            continue;
        }
        let source = fs::read_to_string(&path).expect("panel source");
        let found = raw_views(&source);
        let allowed = budget.get(name).copied().unwrap_or(0);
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
    let view = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/application/view");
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
