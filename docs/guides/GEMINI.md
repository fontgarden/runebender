# Editing fonts with Gemini

Open a working copy of your font in the native Runebender editor.
From a terminal, register the editor and its bundled skills with your client.

```sh
runebender mcp --install gemini-cli --install-skills
```

For Antigravity App and `agy`, replace `gemini-cli` with `antigravity`.
Use `antigravity-desktop` for an installation configured to read the older app-specific MCP file.
Use `--dry-run` to preview paths or `--install-skills --force` to replace customized copies.
Gemini CLI skills go under `~/.gemini/skills/`.
Antigravity App and CLI share `~/.gemini/config/skills/`.
See [Antigravity customization discovery](https://antigravity.google/docs/customization-discovery/).

## Review a glyph in the editor

Choose a model offered by your client, such as Gemini Pro or Flash, and start a new conversation.
Try this request in the client.

> “Connect to my open font, read the current selection, run the Google Fonts QA workflow, and show me a proof of the first actionable finding.”
Check the family, source and glyph the agent reports before reviewing its proposed edits.
Compare the proof before and after the change, approve the proposal in the editor and rerun QA on the edited revision before saving.
The [Antigravity walkthrough](ANTIGRAVITY.md) includes a disposable fixture and an example spacing proposal.

## Work from a terminal or with a local model

Use live MCP for unsaved edits, selection and interactive approval.
For saved sources, use `runebender qa --help` and `runebender proof --help` to build a reproducible shell workflow.
See [Google Fonts builds](GOOGLE-FONTS.md) for export commands.
For local Chat, pair a multimodal Gemma 3 or 4 GGUF with its matching projector, or select an Ollama loopback endpoint.
Follow the [local model setup](LOCAL-MODELS.md) for model placement, sampling and endpoint examples.

## From a finding to an edit

Start with `google_fonts_qa` and keep the returned document revision.
Ask for a model-facing proof of the affected glyphs in the same source.
Use point and anchor labels to identify editable geometry, the thickness heat-map to compare strokes, the curvature comb to inspect bends, and continuity labels to locate joins.
An onion-skin comparison helps you see a small change in place.
Use a contact sheet to check a repeated feature across several glyphs.
Use the opt-in **Agent vision** control when you want to inspect the image the model saw.

Use the default full MCP toolset for guarded semantic edits through `agent_apply`.
Ask for the smallest matching operation, such as `add_extrema`, `correct_contour_direction`, `remove_overlaps`, `fix_compatibility`, or `align_anchor`.
Review the proposed geometry and proof before accepting it.
Rerun the same QA profile with `compare_revision` set to the baseline revision and inspect both the fixed and regressed findings.
To compare two saved sources, use `runebender qa edited.ufo --compare baseline.ufo`.

For example, from a checkout, preview a winding repair on the second master of the Core fixture.

```sh
printf '%s\n' '[{"op":"correct_contour_direction"}]' |
  runebender agent edit --font tests/fixtures/core/Core.designspace --master 1 --glyph A
```

Add `--output-directory` with a new destination path to save a separate edited copy.
For a model-facing PNG, select the glyphs and the exact lenses to draw.

```sh
runebender proof tests/fixtures/core/Core-Regular.ufo --glyphs A,O --annotate points,curvature --out proof.png
```
