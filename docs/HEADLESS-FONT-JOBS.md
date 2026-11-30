# Headless font jobs in Runebender

A book designer could ask a layout assistant, “Build this variable font and show me whether the title still fits at the heavier weight.”
The assistant already has the title, the source and the requested weight.
Runebender could return a usable font, the shaped title with its advance, and a proof the designer can open if the fit changed.
The layout assistant would own the page and the conversation.
Runebender would own the answer about the font.

The first investment I would make is a separately installable headless runner that delivers the exact font it proofed.
The next is a way to reopen an agent’s proposed edit after the agent has gone away.
Both would pay off in an ordinary font build or pull request, on any timetable for agent adoption.

## What transfers from other tools

**Blender gives a render job an explicit target.**
It can render a specified file and frame in the background, while its Python guide documents operators whose behavior depends on the active selection or editor area.
For Runebender, let the caller name the project, source, glyph or text run, axis location and intended output.
Resolving “this glyph” belongs to the client that knows what the person selected. [Blender command-line arguments](https://github.com/blender/blender/blob/main/source/creator/creator_args.cc) · [Operator context](https://github.com/blender/blender/blob/main/doc/python_api/rst/info_gotchas_operators.rst)

**FFprobe lets a caller select the fields it needs.**
Results can be requested as JSON, and FFmpeg can report progress on a separate channel.
A Runebender caller should be able to discover whether a build supports the required operation, format and renderer.
An ordinary job can then return just the expected and actual values, its outcome and references to larger artifacts. [FFprobe](https://ffmpeg.org/ffprobe.html) · [FFmpeg](https://ffmpeg.org/ffmpeg.html)

**Fontra makes an evaluated workflow inspectable as a font.**
Fontra’s CLI runs saved workflows, and its workflow backend reads glyphs, axes, kerning and features from the result.
For Runebender, this suggests a designer should be able to open the result a pipeline produced and continue editing from that exact state.
Ordinary UFO and Designspace sources give that result a life in other tools too. [Fontra workflow command](https://github.com/fontra/fontra/blob/main/src/fontra/workflow/command.py) · [Fontra workflow backend](https://github.com/fontra/fontra/blob/main/src/fontra/backends/workflow.py)

The six-month prediction is a hypothesis about usage.
In the 2025 BlenderGym study of 245 scenes across five editing tasks, the systems tested struggled with edits humans found relatively easy, and the choice of verifier affected performance.
For type, that argues for investing early in checking what a model made. [BlenderGym](https://blendergym.github.io/)

## What already works

Runebender’s Rust library builds independently of the window system.
The executable dispatches font commands before opening the editor, but building that executable still requires the application feature, including windowing, audio and clipboard dependencies.
The Unix headless editor can host the real in-memory workspace and its unsaved edits, but requires an initial glyph and drops those edits at exit.
The disk MCP server can stage proposals, and a separate shell command can install them. [Module boundaries](ARCHITECTURE.md) · [Cargo features](../Cargo.toml) · [Headless host](../src/application/cli/agent_commands.rs) · [Disk tools](LOCAL-AI.md#33-disk-tools) · [Shell proposal commands](../src/application/cli/font_commands/proposals.rs)

A trial on November 30, 2026 used the checkout’s existing debug executable on a disposable copy of the Core family.
Zeroing the Bold master’s A/V class kern from −64 changed the interpolated result at weight 550.
The values below are the advance of A in the shaped string `AV`, in font units. [Core proof cases](../tests/fixtures/core/proofs.json)

| Source | Kerning on | Kerning off | `check-proof` exit |
| --- | ---: | ---: | ---: |
| Original Regular and Bold | 592 | 656 | 0 |
| Only the Bold kern changed | 624 | 656 | 4 |

HarfBuzz independently reproduced all four advances from the exported TTFs.
The repository’s separate Arabic fixture also passed its glyph placement and reference-pixel checks for a fatha on joining behs.
These cases demonstrate a useful unattended task with a known answer.
Judging whether new spacing reads well across unfamiliar words is a different experiment. [HarfBuzz utilities](https://harfbuzz.github.io/utilities.html) · [Arabic proof case](../tests/fixtures/arabic/proofs.json) · [Spacing trial and its limits](AGENT-SPACING.md#example-proof-sheet)

## Decisions to make now

1. **Release the headless runner alongside the editor.**
   Keep the Rust `Project`, strict compiler and proof engine as the shared implementation behind the editor, CLI and MCP.
   Start with `info`, `compile` and `check-proof` on a clean Linux CI machine.
   Publish a versioned executable with a checksum and one working example using the Core fixture.
   Placement checks should run with no display, GPU or model installed.
   Advertise optional renderers separately so a client requesting pixel checks can detect a missing dependency before starting. [Cargo targets](../Cargo.toml) · [Project proof requirements](PROJECT-PROOFS.md)

2. **Give callers a complete job with a small, versioned result.**
   Start by extending `check-proof` to write the font, report and any requested images from one strict compiled snapshot.
   Today `compile` and `check-proof` each load and compile the source independently.
   A saved result should name the input digest, compiler and renderer when used, proof recipe, output digest and failing cases.
   A caller can then verify that the font it delivers is the one Runebender checked.
   Use the same request and result from shell and MCP, and keep the existing low-level tools available for unusual edits.
   Test whether a new client can finish the ordinary job from a brief description and an example. [Compile command](../src/application/cli/font_commands.rs) · [Proof command](../src/application/cli/proof_check.rs) · [Existing proof metadata](../src/automation/agent_proof.rs) · [Agent tool evaluation](https://www.anthropic.com/research/writing-tools-for-agents)

3. **Make a proposed change outlive its session.**
   For editing jobs, capture a named source revision, stage edits on a detached copy and return the editable candidate, a scoped change record and before/after word proofs.
   Capture project-supplied design rules such as approved widths or frozen glyphs with the job so a later reviewer knows what the agent was asked to preserve.
   The existing worker export already handles relative feature includes and preserved UFO payloads, but deliberately strips the named task’s proposal.
   Reuse the underlying staged export for a candidate with the intended edits present.
   Publish a completed manifest only when its artifacts are readable, and let an exact retry retrieve that result by job ID.
   Reuse of that ID with different inputs should report a conflict.
   Recheck the source and affected dependencies before applying to a live project, then apply the reviewed change as one undo step.
   A stale result should still open for comparison. [Detached source export](../src/font/project/save_as.rs) · [Design context](../src/automation/context.rs) · [Recovery and grants](AI-ARCHITECTURE-CHECKLIST.md#g-define-extension-trust-and-recoverable-runs)

4. **Design the human handoff around the word.**
   A person coming from a layout app should first see their own text, weight and feature settings, with the difference highlighted.
   From that word they should be able to reach the affected glyph, anchor or kerning pair and keep drawing.
   Native Agent Proof already compares words for a single proposed glyph.
   Extend that interaction to a saved result with several related changes, then let the browser open the same result for lightweight review.
   Prioritize a proof that can travel with the font over requiring two live editors to share a connection. [Current Agent Proof workflow](AGENT-SPACING.md#review-a-proposed-change-in-the-editor) · [Browser source handling](../web/README.md)

Keep model selection in the calling application.
A layout assistant, a local model and a CI script can all request the same deterministic proof.
For a later hosted service, start with the built-in operations and a caller-owned output directory.
The present external-worker contract runs trusted local programs.
Running uploaded jobs for unrelated users would require isolated workers and host-enforced access to inputs, outputs and source writes. [Worker contract](WORKER-CONTRACT.md) · [Existing tool effects](../src/automation/tool_contracts.rs)

## How to decide what to build next

**First pilot — deliver a proof from a font repository.**
Use a downstream CI job, such as one in a willing Font.Garden project, to install a pinned runner and return the tested TTF, a short report and a reviewable word proof.
Run the clean and deliberately broken Core cases and the Arabic reference case.
Add Regular and Bold endpoint cases so the report can distinguish a change to one master from a change at both.
Record fresh-install success, time to first result and agreement between the report, the shipped bytes and an independent shaper.
Success means a downstream maintainer can diagnose the broken master from the artifacts and reproduce the result from the published example.

**Second pilot — deliver an edit a designer would keep.**
On a disposable copy of Virtua Grotesk, ask an outside client to correct one suspect sidebearing and deliver a candidate someone can reopen tomorrow.
Include a clean control, an intentionally tight design choice, held-out words and an intermediate weight.
Have the designer judge before/after words blind and compare the review time with doing the task by hand.
Record false alarms, accepted corrections, unintended source changes and cost per accepted edit.
Interrupt the job once and change the working source once to exercise recovery and stale review.
If the chief failure is poor judgment, improve the evidence and evaluation corpus before adding more generators or parallel agents. [Existing Virtua experiments](AGENT-SPACING.md#an-initial-bounded-trial)

The same contract would support a more creative brief such as “draw two alternate R legs for this title and keep the advance.”
Each candidate could carry its contours, source revision and proof in the title alongside the original.
The designer could choose one, redraw a terminal, and carry the editable result into the next round.
