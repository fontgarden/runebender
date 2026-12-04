---
name: runebender-google-fonts-qa
description: Check an open Runebender font with Fontspector, inspect glyph findings with visual proofs, and prepare and verify designer-approved fixes.
surface: runebender-live-v1
---

# Google Fonts quality checks

1. Connect to the selected live document with `editor_sessions` and `editor_connect` if needed.
   Confirm the project and its revision with `editor_context`.
2. Run `google_fonts_qa` with the Google Fonts profile and the requested glyphset.
   Record the returned `document_revision` and cite check IDs and editable glyph names from the report.
3. For a glyph finding, use the stable source ID from `project_info`, read its revision with `read_glyph`, and inspect it using `analyze_glyph` and `proof`.
   Use `review_proof` when the designer has pinned a comparison or annotated it.
4. If the designer requested a correction, stage `propose_edits` with the glyph revision you read.
   Use `suggested_operations` as candidates to verify against the source geometry.
   Share the proposal and visual evidence for approval.
5. After the designer approves and installs the proposal in the editor, rerun `google_fonts_qa` with the original profile, glyphset, and `compare_revision` set to the recorded revision.
   Report `delta.fixed` and `delta.regressed` alongside the current `passed` result before the designer saves.
   A proposal waiting for installation does not affect the live QA report.
