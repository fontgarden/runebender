---
name: runebender-google-fonts-qa
description: Check an open Runebender font with Fontspector, inspect glyph findings with visual proofs, and prepare and verify designer-approved fixes.
surface: runebender-live-v1
---

# Google Fonts quality checks

1. Connect to the selected live document with `editor_sessions` and `editor_connect` if needed.
   Confirm the project and its revision with `editor_context`.
2. Run `google_fonts_qa` with the Google Fonts profile and the requested glyphset.
   Cite check IDs and editable glyph names from the report.
3. For a glyph finding, use the stable source ID from `project_info`, read its revision with `read_glyph`, and inspect it using `analyze_glyph` and `proof`.
   Use `review_proof` when the designer has pinned a comparison or annotated it.
4. If the designer requested a correction, stage `propose_edits` with the glyph revision you read.
   Share the proposal and visual evidence for approval.
5. After the designer approves and installs the proposal in the editor, rerun the same QA profile on that unsaved revision.
   Report which checks changed and any new findings before the designer saves.
   A proposal waiting for installation does not affect the live QA report.
