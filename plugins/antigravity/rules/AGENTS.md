# Runebender Font Design Rules

- Prefer Runebender's live MCP tools over direct filesystem edits whenever a Runebender editor or sidecar session is open.
- Read `project_info`, `editor_context`, and `design_context` before judging or proposing changes to a glyph.
- Stage all outline, metric, and traced-image edits as proposals (`propose_edits` or `trace_image_proposal`). Never save the font automatically; the designer installs proposals and saves.
- Respect mark labels: green-graded glyphs are frozen references; never set green or yellow and never clear a mark.
- For missing glyphs, use the `runebender-draft-glyph` workflow (Nano Banana `image-generator` + `trace_image_proposal`) with zero API key setup.
