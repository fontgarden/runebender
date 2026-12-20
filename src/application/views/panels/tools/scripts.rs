// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The Scripts rail: draft editing, runtime availability, and proposal review.

use std::sync::Arc;

use crate::application::controller::features::scripts::ScriptDraft;
#[cfg(not(target_arch = "wasm32"))]
use crate::application::design::recipes::rows::{ActionItem, RowButton};
use crate::application::design::recipes::{
    Group, Row, click,
    rows::{TextAreaSize, TextField, Tone},
    section_of,
};
use crate::application::state::workspace::Workspace;
use crate::application::widgets::scroll_viewport::portal;
use xilem::WidgetView;

struct ScriptTemplate {
    label: &'static str,
    filename: &'static str,
    parameters: &'static str,
    content: &'static str,
}

const BLANK_SCRIPT: ScriptTemplate = ScriptTemplate {
    label: "New Script",
    filename: "new_script.py",
    parameters: "{}",
    content: concat!(
        "import json\n",
        "import sys\n",
        "\n",
        "data = json.load(sys.stdin)\n",
        "info = data.get(\"font_info\") or {}\n",
        "family = info.get(\"family_name\") or \"Untitled\"\n",
        "style = info.get(\"style_name\") or \"Regular\"\n",
        "\n",
        "reads = []\n",
        "edits = []\n",
        "lines = [f\"{family} {style} ({len(data['layers'])} glyph(s))\"]\n",
        "\n",
        "for layer in data[\"layers\"]:\n",
        "    glyph = layer[\"guard\"][\"glyph\"]\n",
        "    width = layer[\"width\"]\n",
        "    lines.append(f\"  {glyph}: width={width:g}\")\n",
        "    reads.append(layer[\"guard\"])\n",
        "\n",
        "json.dump(\n",
        "    {\n",
        "        \"schema_version\": data[\"schema_version\"],\n",
        "        \"job_id\": data[\"job_id\"],\n",
        "        \"input_hash\": data[\"input_hash\"],\n",
        "        \"report\": \"\\n\".join(lines),\n",
        "        \"reads\": reads,\n",
        "        \"edits\": edits,\n",
        "    },\n",
        "    sys.stdout,\n",
        ")\n",
    ),
};

const STARTER_MACROS: [ScriptTemplate; 3] = [
    ScriptTemplate {
        label: "Spacing Audit",
        filename: "spacing_audit.py",
        parameters: r#"{"min_sidebearing": 0}"#,
        content: concat!(
            "import json\n",
            "import sys\n",
            "\n",
            "data = json.load(sys.stdin)\n",
            "params = data.get(\"parameters\") or {}\n",
            "min_sb = float(params.get(\"min_sidebearing\", 0))\n",
            "info = data.get(\"font_info\") or {}\n",
            "kerning = data.get(\"kerning\") or {}\n",
            "kern_pairs = sum(len(seconds) for seconds in kerning.values())\n",
            "\n",
            "reads = []\n",
            "lines = []\n",
            "flagged = 0\n",
            "\n",
            "for layer in data[\"layers\"]:\n",
            "    glyph = layer[\"guard\"][\"glyph\"]\n",
            "    width = layer[\"width\"]\n",
            "    xs = [\n",
            "        pt[\"x\"]\n",
            "        for contour in layer.get(\"contours\", [])\n",
            "        for pt in contour.get(\"points\", [])\n",
            "    ]\n",
            "    reads.append(layer[\"guard\"])\n",
            "    if not xs:\n",
            "        kind = \"component\" if layer.get(\"components\") else \"empty\"\n",
            "        lines.append(f\"{glyph}: width={width:g} ({kind})\")\n",
            "        continue\n",
            "    lsb = min(xs)\n",
            "    rsb = width - max(xs)\n",
            "    warn = \"\"\n",
            "    if lsb < min_sb or rsb < min_sb:\n",
            "        flagged += 1\n",
            "        warn = \"  [check]\"\n",
            "    lines.append(f\"{glyph}: width={width:g} lsb={lsb:g} rsb={rsb:g}{warn}\")\n",
            "\n",
            "upm = info.get(\"units_per_em\")\n",
            "header = (\n",
            "    f\"Spacing audit: {len(reads)} glyph(s), {flagged} flagged\"\n",
            "    f\" (min_sidebearing={min_sb:g}, kerning_pairs={kern_pairs}\"\n",
            "    + (f\", upm={upm:g}\" if upm is not None else \"\")\n",
            "    + \")\"\n",
            ")\n",
            "\n",
            "json.dump(\n",
            "    {\n",
            "        \"schema_version\": data[\"schema_version\"],\n",
            "        \"job_id\": data[\"job_id\"],\n",
            "        \"input_hash\": data[\"input_hash\"],\n",
            "        \"report\": \"\\n\".join([header, *lines]),\n",
            "        \"reads\": reads,\n",
            "        \"edits\": [],\n",
            "    },\n",
            "    sys.stdout,\n",
            ")\n",
        ),
    },
    ScriptTemplate {
        label: "Round Metrics",
        filename: "round_metrics.py",
        parameters: r#"{"grid": 1}"#,
        content: concat!(
            "import json\n",
            "import sys\n",
            "\n",
            "data = json.load(sys.stdin)\n",
            "params = data.get(\"parameters\") or {}\n",
            "grid = float(params.get(\"grid\", 1))\n",
            "if grid <= 0:\n",
            "    raise ValueError(\"parameters.grid must be greater than zero\")\n",
            "\n",
            "def snap(value):\n",
            "    return round(value / grid) * grid\n",
            "\n",
            "reads = []\n",
            "edits = []\n",
            "changed_widths = 0\n",
            "changed_anchors = 0\n",
            "\n",
            "for layer in data[\"layers\"]:\n",
            "    ops = []\n",
            "    new_width = snap(layer[\"width\"])\n",
            "    if new_width != layer[\"width\"]:\n",
            "        ops.append({\"op\": \"set_width\", \"width\": new_width})\n",
            "        changed_widths += 1\n",
            "    for anchor in layer.get(\"anchors\", []):\n",
            "        nx = snap(anchor[\"x\"])\n",
            "        ny = snap(anchor[\"y\"])\n",
            "        if nx != anchor[\"x\"] or ny != anchor[\"y\"]:\n",
            "            ops.append(\n",
            "                {\n",
            "                    \"op\": \"set_anchor\",\n",
            "                    \"anchor_id\": anchor[\"id\"],\n",
            "                    \"x\": nx,\n",
            "                    \"y\": ny,\n",
            "                }\n",
            "            )\n",
            "            changed_anchors += 1\n",
            "    if ops:\n",
            "        edits.append({\"target\": layer[\"guard\"], \"operations\": ops})\n",
            "    else:\n",
            "        reads.append(layer[\"guard\"])\n",
            "\n",
            "report = (\n",
            "    f\"Rounded metrics to grid {grid:g}: \"\n",
            "    f\"{changed_widths} width(s), {changed_anchors} anchor(s) across \"\n",
            "    f\"{len(data['layers'])} glyph(s).\"\n",
            ")\n",
            "\n",
            "json.dump(\n",
            "    {\n",
            "        \"schema_version\": data[\"schema_version\"],\n",
            "        \"job_id\": data[\"job_id\"],\n",
            "        \"input_hash\": data[\"input_hash\"],\n",
            "        \"report\": report,\n",
            "        \"reads\": reads,\n",
            "        \"edits\": edits,\n",
            "    },\n",
            "    sys.stdout,\n",
            ")\n",
        ),
    },
    ScriptTemplate {
        label: "Scale Widths",
        filename: "scale_widths.py",
        parameters: r#"{"factor": 1.05, "round": true}"#,
        content: concat!(
            "import json\n",
            "import sys\n",
            "\n",
            "data = json.load(sys.stdin)\n",
            "params = data.get(\"parameters\") or {}\n",
            "factor = float(params.get(\"factor\", 1.05))\n",
            "do_round = bool(params.get(\"round\", True))\n",
            "if factor <= 0:\n",
            "    raise ValueError(\"parameters.factor must be greater than zero\")\n",
            "\n",
            "reads = []\n",
            "edits = []\n",
            "lines = []\n",
            "\n",
            "for layer in data[\"layers\"]:\n",
            "    glyph = layer[\"guard\"][\"glyph\"]\n",
            "    old_width = layer[\"width\"]\n",
            "    new_width = old_width * factor\n",
            "    if do_round:\n",
            "        new_width = float(round(new_width))\n",
            "    if new_width != old_width:\n",
            "        edits.append(\n",
            "            {\n",
            "                \"target\": layer[\"guard\"],\n",
            "                \"operations\": [{\"op\": \"set_width\", \"width\": new_width}],\n",
            "            }\n",
            "        )\n",
            "        lines.append(f\"  {glyph}: {old_width:g} -> {new_width:g}\")\n",
            "    else:\n",
            "        reads.append(layer[\"guard\"])\n",
            "\n",
            "header = (\n",
            "    f\"Scaled {len(edits)} of {len(data['layers'])} glyph width(s) \"\n",
            "    f\"by {factor:g}\"\n",
            ")\n",
            "\n",
            "json.dump(\n",
            "    {\n",
            "        \"schema_version\": data[\"schema_version\"],\n",
            "        \"job_id\": data[\"job_id\"],\n",
            "        \"input_hash\": data[\"input_hash\"],\n",
            "        \"report\": \"\\n\".join([header, *lines]),\n",
            "        \"reads\": reads,\n",
            "        \"edits\": edits,\n",
            "    },\n",
            "    sys.stdout,\n",
            ")\n",
        ),
    },
];

fn load_script_template(app: &mut Workspace, template: &ScriptTemplate) {
    if app
        .scripts
        .draft
        .as_ref()
        .is_some_and(|draft| draft.dirty && draft.content != template.content)
    {
        app.scripts.notice =
            Some("Save or discard the current script before replacing its edited draft".into());
        return;
    }
    app.scripts.draft = Some(ScriptDraft {
        name: template.filename.into(),
        content: template.content.into(),
        dirty: false,
        revision: None,
        saved_name: None,
    });
    app.scripts.parameters = template.parameters.into();
    app.scripts.proposal = None;
    app.scripts.notice = Some(format!("Loaded {} without running", template.filename));
}

pub(crate) fn scripts_panel(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let mut groups = vec![editor(app), starters(app)];
    #[cfg(not(target_arch = "wasm32"))]
    {
        groups.push(library(app));
        groups.extend(run(app));
    }
    #[cfg(target_arch = "wasm32")]
    groups.push(Group::new(
        "Runtime",
        vec![Row::meta(
            "Saving and Python execution are available in the desktop app.".into(),
        )],
    ));
    groups.extend(proposal(app));
    if let Some(notice) = &app.scripts.notice {
        groups.push(Group::new("", vec![Row::SelectableText(notice.clone())]));
    }
    portal(section_of(app, "Scripts", "Scripts", groups).mount()).constrain_horizontal(true)
}

fn editor(app: &Workspace) -> Group {
    let Some(draft) = &app.scripts.draft else {
        return Group::new(
            "",
            vec![
                Row::meta(
                    "Create a script, pick a starter macro, or open an artifact from Chat.".into(),
                ),
                Row::Primary {
                    text: BLANK_SCRIPT.label.into(),
                    on_click: click(|app| load_script_template(app, &BLANK_SCRIPT)),
                },
            ],
        );
    };
    let (dirty, tone) = if draft.dirty {
        ("Unsaved changes", Tone::Warning)
    } else if draft.saved_name.is_some() {
        ("Saved", Tone::Neutral)
    } else {
        ("Not saved", Tone::Neutral)
    };
    Group::new(
        "Draft",
        vec![
            Row::Meta {
                text: dirty.into(),
                tone,
            },
            Row::InlineField(TextField::new(
                "Name",
                "Script name.py",
                draft.name.clone(),
                Workspace::script_name_changed,
            )),
            Row::TextArea {
                caption: "",
                value: draft.content.clone(),
                size: TextAreaSize::Editor,
                on_change: Arc::new(Workspace::script_content_changed),
            },
            Row::TextArea {
                caption: "Parameters · JSON Object",
                value: app.scripts.parameters.clone(),
                size: TextAreaSize::Compact,
                on_change: Arc::new(Workspace::script_parameters_changed),
            },
            Row::SelectableText(app.script_scope_label()),
        ],
    )
}

fn starters(app: &Workspace) -> Group {
    let chosen = app.scripts.draft.as_ref().and_then(|draft| {
        STARTER_MACROS
            .iter()
            .position(|template| draft.name == template.filename)
    });
    let mut rows = vec![Row::Chips {
        items: STARTER_MACROS
            .iter()
            .map(|template| template.label.into())
            .collect(),
        chosen,
        on_pick: Arc::new(|app, index| {
            if let Some(template) = STARTER_MACROS.get(index) {
                load_script_template(app, template);
            }
        }),
    }];
    if app.scripts.draft.is_some() {
        rows.push(Row::Secondary {
            text: BLANK_SCRIPT.label.into(),
            on_click: click(|app| load_script_template(app, &BLANK_SCRIPT)),
        });
    }
    Group::new("Starter Macros", rows)
}

#[cfg(not(target_arch = "wasm32"))]
fn library(app: &Workspace) -> Group {
    let folder = if app.scripts.library.is_some() {
        Row::ButtonRow([
            RowButton::new("Choose Folder", Workspace::choose_script_library),
            RowButton::new("Refresh", Workspace::refresh_script_library),
        ])
    } else {
        Row::Secondary {
            text: "Choose Folder".into(),
            on_click: click(Workspace::choose_script_library),
        }
    };
    let mut rows = vec![folder];
    if app.scripts.draft.is_some() {
        rows.push(Row::Secondary {
            text: "Save".into(),
            on_click: click(Workspace::save_script_draft),
        });
    }
    if app.scripts.library.is_none() {
        return Group::new("Library", rows);
    }
    rows.push(Row::field(TextField::new(
        "",
        "Search scripts",
        app.scripts.library_filter.clone(),
        |app, value| app.scripts.library_filter = value,
    )));
    let filter = app.scripts.library_filter.trim().to_lowercase();
    let items: Vec<_> = app
        .scripts
        .library_items
        .iter()
        .filter(|item| {
            filter.is_empty()
                || item.name.to_lowercase().contains(&filter)
                || item
                    .description
                    .as_deref()
                    .is_some_and(|description| description.to_lowercase().contains(&filter))
        })
        .map(|item| {
            let name = item.name.clone();
            let age = item
                .modified
                .and_then(|modified| modified.elapsed().ok())
                .map_or_else(
                    || "date unavailable".into(),
                    |elapsed| {
                        let seconds = elapsed.as_secs();
                        if seconds < 60 {
                            "updated just now".into()
                        } else if seconds < 3_600 {
                            format!("updated {} min ago", seconds / 60)
                        } else if seconds < 86_400 {
                            format!("updated {} hr ago", seconds / 3_600)
                        } else {
                            format!("updated {} days ago", seconds / 86_400)
                        }
                    },
                );
            let description = item.description.as_deref().unwrap_or("Python");
            ActionItem {
                name: item.name.clone(),
                detail: format!("{description} · {} B · {age}", item.size),
                on_click: click(move |app| app.open_saved_script(&name)),
                selected: false,
                action: None,
            }
        })
        .collect();
    if !items.is_empty() {
        rows.push(Row::ActionList(items));
    }
    Group::new("Library", rows)
}

#[cfg(not(target_arch = "wasm32"))]
fn run(app: &Workspace) -> Option<Group> {
    let rows = if let Some(run) = &app.scripts.running {
        vec![Row::Quiet {
            text: format!("Cancel Job {}", run.handle.get()),
            on_click: click(Workspace::cancel_script_run),
        }]
    } else if app.scripts.draft.is_some() {
        vec![Row::Primary {
            text: "Run".into(),
            on_click: click(Workspace::run_script_draft),
        }]
    } else {
        return None;
    };
    Some(Group::new("Runtime", rows))
}

fn proposal(app: &Workspace) -> Option<Group> {
    let proposal = app.scripts.proposal.as_ref()?;
    let operations = proposal
        .result
        .edits
        .iter()
        .map(|edit| edit.operations.len())
        .sum::<usize>();
    let stale = app.script_proposal_stale_reason();
    let mut rows = vec![
        Row::SelectableText(format!(
            "Inspected {} layers · proposes {} changes in {} layers",
            proposal.input.layers.len(),
            operations,
            proposal.result.edits.len()
        )),
        Row::SelectableText(proposal.result.report.clone()),
    ];
    if !proposal.stderr.trim().is_empty() {
        rows.push(Row::SelectableText(format!(
            "Diagnostics\n{}",
            proposal.stderr.trim()
        )));
    }
    if let Some(reason) = stale {
        rows.push(Row::Prose {
            text: format!("Preview stale · {reason}"),
            tone: Tone::Danger,
        });
    } else {
        #[cfg(unix)]
        if !proposal.result.edits.is_empty() {
            rows.push(Row::Secondary {
                text: format!("Apply {operations} Changes"),
                on_click: click(Workspace::apply_script_proposal),
            });
        }
    }
    if proposal.applied {
        rows.push(Row::Quiet {
            text: "Undo Applied Script".into(),
            on_click: click(Workspace::undo_script_apply),
        });
    }
    Some(Group::new("Report", rows))
}
