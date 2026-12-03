// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Translate Masonry's incremental AccessKit tree into browser controls and text selections.

use accesskit_consumer::{Node, Tree, TreeChangeHandler};
use masonry::accesskit::{
    Action, ActionData, ActionRequest, NodeId, Role, TextSelection, TreeId, TreeUpdate,
};
use serde_json::{Value, json};

#[derive(Default)]
pub(super) struct Accessibility {
    tree: Option<Tree>,
    changed: bool,
}

struct Changes(bool);
impl TreeChangeHandler for Changes {
    fn node_added(&mut self, _: &Node<'_>) {
        self.0 = true;
    }
    fn node_updated(&mut self, _: &Node<'_>, _: &Node<'_>) {
        self.0 = true;
    }
    fn node_removed(&mut self, _: &Node<'_>) {
        self.0 = true;
    }
    fn focus_moved(&mut self, _: Option<&Node<'_>>, _: Option<&Node<'_>>) {
        self.0 = true;
    }
}

impl Accessibility {
    pub(super) fn update(&mut self, update: TreeUpdate) {
        if let Some(tree) = &mut self.tree {
            if update.nodes.is_empty() && tree.state().focus_in_tree().locate().0 == update.focus {
                return;
            }
            let mut changes = Changes(false);
            tree.update_and_process_changes(update, &mut changes);
            self.changed |= changes.0;
        } else {
            self.tree = Some(Tree::new(update, true));
            self.changed = true;
        }
    }

    pub(super) fn take(&mut self, scale: f64) -> Option<Value> {
        if !std::mem::take(&mut self.changed) {
            return None;
        }
        let state = self.tree.as_ref()?.state();
        let mut nodes = Vec::new();
        collect(&state.root(), None, scale, &mut nodes);
        Some(json!({"focus": state.focus_in_tree().locate().0.0.to_string(), "nodes": nodes}))
    }

    pub(super) fn request(
        &self,
        id: &str,
        kind: &str,
        anchor: usize,
        focus: usize,
    ) -> Option<ActionRequest> {
        let id = NodeId(id.parse().ok()?);
        let state = self.tree.as_ref()?.state();
        let node = state.node_by_tree_local_id(id, TreeId::ROOT)?;
        if node.is_disabled() || node.is_hidden() {
            return None;
        }
        let (action, data) = match kind {
            "focus" => (Action::Focus, None),
            "click" => (Action::Click, None),
            "scrollIntoView" => (Action::ScrollIntoView, None),
            "increment" => (Action::Increment, None),
            "decrement" => (Action::Decrement, None),
            "selection" if node.is_focused_in_tree() && node.supports_text_ranges() => {
                let anchor = node.text_position_from_global_utf16_index(anchor)?.to_raw();
                let focus = node.text_position_from_global_utf16_index(focus)?.to_raw();
                (
                    Action::SetTextSelection,
                    Some(ActionData::SetTextSelection(TextSelection {
                        anchor,
                        focus,
                    })),
                )
            }
            _ => return None,
        };
        // Masonry handles ScrollIntoView for any interactive descendant and sends the
        // request up to the enclosing scroll portals.
        if action != Action::ScrollIntoView && !node.data().supports_action(action) {
            return None;
        }
        Some(ActionRequest {
            action,
            target_tree: TreeId::ROOT,
            target_node: id,
            data,
        })
    }
}

fn collect(node: &Node<'_>, parent: Option<&str>, scale: f64, output: &mut Vec<Value>) {
    if node.is_hidden() || node.role() == Role::TextRun {
        return;
    }
    let id = node.locate().0.0.to_string();
    let data = node.data();
    let focusable = data.supports_action(Action::Focus);
    let clickable = data.supports_action(Action::Click);
    let text = node.is_text_input();
    let include =
        node.role() != Role::GenericContainer || focusable || clickable || data.label().is_some();
    if include {
        let bounds = node.bounding_box().map(|r| {
            [
                r.x0 / scale,
                r.y0 / scale,
                r.width() / scale,
                r.height() / scale,
            ]
        });
        let selection = (text && node.is_focused_in_tree() && node.supports_text_ranges())
            .then(|| {
                Some([
                    node.text_selection_anchor()?.to_global_utf16_index(),
                    node.text_selection_focus()?.to_global_utf16_index(),
                ])
            })
            .flatten();
        // The consumer value omits multiline document contents. The browser textarea
        // needs the actual text to interpret its UTF-16 selection and clipboard events.
        let value = if text && node.is_multiline() && node.supports_text_ranges() {
            Some(node.document_range().text())
        } else {
            node.value()
        };
        output.push(json!({
            "id": id, "parent": parent, "role": format!("{:?}", node.role()),
            "label": node.label(), "description": node.description(), "value": value,
            "keyShortcuts": data.keyboard_shortcut(),
            "activeDescendant": data.active_descendant().map(|id| id.0.to_string()),
            "placeholder": data.placeholder(), "bounds": bounds, "focusable": focusable,
            "clickable": clickable, "text": text, "selection": selection,
            "disabled": node.is_disabled(), "readOnly": text && node.is_read_only(),
            "checked": node.toggled().map(|value| format!("{value:?}")), "expanded": data.is_expanded(),
            "selected": node.is_selected(), "numeric": node.numeric_value(), "min": node.min_numeric_value(),
            "max": node.max_numeric_value()
        }));
    }
    // The descendants of a browser button are presentational. A button with an explicit
    // name and description already exposes its complete content through those properties.
    if text
        || (node.role() == Role::Button && data.label().is_some() && data.description().is_some())
    {
        return;
    }
    for child in node.children() {
        collect(
            &child,
            if include { Some(&id) } else { parent },
            scale,
            output,
        );
    }
}
