# Engineering backlog

These items carry forward findings from the [November reviews](archive/README.md) that still have a corresponding gap in the code.
The review checked source paths, not runtime behavior.
The final section records substantial questions that still need a reproducer or measurements.

## Saving and source fidelity

- Recover an interrupted native multi-master save on reopen. [Publication] still keeps the rollback state in memory while it replaces targets one at a time, so test a process exit at each replacement boundary and require one complete revision on reopen.
- Add undo and redo for Add Glyph, Duplicate Glyph, and Remove Glyph across masters. [Glyph commands] update the inventory, but these edits still need history entries that restore the glyphs, source references, and selection together.
- Preserve native per-point fields through outline edits. [Fontra write-back] rebuilds the native path when shapes change, so add a fixture with identifiable point metadata and verify that editing or splitting a contour retains fields on surviving points.
- Preserve GDEF semantics for explicit UFO `unassigned` and `component` categories. [Compiler metadata] still rejects them during compilation, so verify the emitted classes in exported fonts.
- Recognize actual feature include statements when importing Babelfont sources. [Babelfont import] rejects any feature text containing the substring `include`, including comments, so distinguish those cases and test the source-loading contract separately.
- Publish MCP client configuration and disk graph saves atomically. [MCP installation] and [graph serialization] still write directly to the destination, so test that a failed update leaves the previous file readable.

## Text, drawing, and accessibility

- Use the visual run order for horizontal caret movement and selection. [Text buffer navigation] still steps according to the line direction, so test keyboard and pointer placement at both sides of a mixed-direction boundary such as `AאבB`.
- Match live and exported kerning when a nondefault master has an empty table. [Live layout] builds its variation model from all masters, while [static export] skips empty nondefault kerning tables, so compare intermediate advances with a small exported fixture.
- Connect manual kerning drags to the Text tool. [The text buffer] has a drag lifecycle without a caller in the editor canvas, so test visible movement, commit, and undo together.
- Reconcile the joining-context generator with the Unicode data used by shaping. [Context samples] still use a handwritten table, so preserve intentional sample choices and test the supported Arabic, Persian, and Urdu forms when sharing Unicode properties.
- Give the glyph grid individually accessible cells and an open action. [The grid] announces the selected name through its canvas description, so verify selecting and opening a glyph with VoiceOver in a native window.

## Agent and model workflows

- Review Virtua draft quality with a known-sketch control and a fresh medial Arabic sample. Follow the [brush trial](guides/VIRTUA-REGULAR-TESTING.md) and record which drafts preserve the intended joins and structure and how much correction they need.
- Make local chat server startup cancellable. [The llama.cpp launcher] polls until a deadline, so verify that cancelling during readiness waiting stops the owned child and clears the pending request.
- Define recovery and authorization for detached headless jobs before adding durable execution. The [headless jobs design record](design-notes/HEADLESS-FONT-JOBS.md#decisions-to-make-now) captures the proposed run identity, proof, and publication boundaries.

## Architecture and performance

- Reduce the dependencies that run against the [module order](ARCHITECTURE.md). Start with the smallest library dependency that can move while keeping the layering test and existing call sites working.
- Keep dependency fork changes and upstream proposals in the [upstream tracker](upstream/README.md), which records the evidence and current workarounds.

## Reports to recheck

- Reproduce macOS Quit with a dirty font, unapplied text, and active jobs before changing the termination path. [Nov 23 data safety](archive/QUALITY-REVIEW-2026-11-23.md#phase-1-data-safety)
- Recheck the reported canvas and graph input defects with real pointer and keyboard events, especially focus during metrics editing and cancellation during a drag. [Nov 9 canvas and graph findings](archive/AUDIT-2026-11-09.md#5-other-bugs)
- Measure rebuild and background-job costs before scheduling broad state or supervisor refactors. [Nov 23 reactive architecture](archive/QUALITY-REVIEW-2026-11-23.md#phase-4-reactive-architecture) · [Baseline and recent measurements](development/BENCHMARKS.md)
- Qualify persistence and interaction through the deployed browser iframe. The local browser tests cover core flows, and the [browser review](archive/ENGINEERING-REVIEW-2026-11-25.md#browser-usability-research--november-25-2026) records the deployment and input cases to exercise.
- Recheck the [audit’s local tooling and file-handling findings](archive/AUDIT-2026-11-09.md#3-security) against the current code before treating individual reports as open defects.

[Publication]: ../src/font/persistence/mod.rs
[Glyph commands]: ../src/application/editor/commands.rs
[Fontra write-back]: ../src/formats/fontra.rs
[Compiler metadata]: ../src/font/compiler/metadata.rs
[Babelfont import]: ../src/formats/babelfont_import.rs
[MCP installation]: ../src/application/cli/mcp_install.rs
[graph serialization]: ../src/workflows/graph.rs
[Text buffer navigation]: ../src/text/buffer/mod.rs
[Live layout]: ../src/text/layout_tables.rs
[static export]: ../src/font/compiler/hoi_export.rs
[The text buffer]: ../src/text/buffer/kerning.rs
[Context samples]: ../src/text/contexts.rs
[The grid]: ../src/application/view/canvas/grid.rs
[The llama.cpp launcher]: ../src/workflows/llama_server.rs
