# Engineering backlog

These items carry forward findings from the [November reviews](archive/README.md) that still have a corresponding gap in the code.
The review checked source paths, not runtime behavior.
The final section records substantial questions that still need a reproducer or measurements.

## Saving and source fidelity

- Extend interrupted multi-master save recovery to platforms outside Linux and macOS.
  Native [publication] uses a durable forward-recovery journal on Linux and macOS.
- Preserve native per-point fields through outline edits. [Fontra write-back] rebuilds the native path when shapes change, so add a fixture with identifiable point metadata and verify that editing or splitting a contour retains fields on surviving points.

## Text, drawing, and accessibility

- Reconcile the joining-context generator with the Unicode data used by shaping. [Context samples] still use a handwritten table, so preserve intentional sample choices and test the supported Arabic, Persian, and Urdu forms when sharing Unicode properties.
- Verify selecting and opening a glyph with VoiceOver in a native window.
  [The grid] exposes its visible cells and selection through AccessKit.

## Agent and model workflows

- Review Virtua draft quality with a known-sketch control and a fresh medial Arabic sample. Follow the [brush trial](guides/VIRTUA-REGULAR-TESTING.md) and record which drafts preserve the intended joins and structure and how much correction they need.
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

[Publication]: ../crates/runebender_core/src/font/persistence/mod.rs
[Fontra write-back]: ../crates/runebender_core/src/formats/fontra.rs
[Context samples]: ../crates/runebender_core/src/text/contexts.rs
[The grid]: ../src/application/views/modes/glyph_grid.rs
