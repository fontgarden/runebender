# Headless font jobs in Runebender

For a runnable command and a checked-in fixture, start with [project proofs](../guides/PROJECT-PROOFS.md).
The November 30 trials and proposed CLI extensions below record the design work.

A book designer could ask a layout assistant, “Build this variable font and show me whether the title still fits at the heavier weight.”
The assistant already has the title, the source and the requested weight.
Runebender could return a usable font, the shaped title with its advance, and a proof the designer can open if the fit changed.
The layout assistant would own the page and the conversation.
Runebender would own the answer about the font.

The primary interface for an agent with a shell should be the Runebender CLI.
The first investment I would make is a separately installable headless runner where an agent can identify a source, make a scoped edit and verify it in the exact font it delivers.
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
The disk MCP server can stage proposals, and a separate shell command can install them. [Module boundaries](../ARCHITECTURE.md) · [Cargo features](../../Cargo.toml) · [Headless host](../../src/application/cli/agent_commands.rs) · [Disk tools](../LOCAL-AI.md#33-disk-tools) · [Shell proposal commands](../../src/application/cli/font_commands/proposals.rs)

A trial on November 30, 2026 used the checkout’s existing debug executable on a disposable copy of the Core family.
Zeroing the Bold master’s A/V class kern from −64 changed the interpolated result at weight 550.
The values below are the advance of A in the shaped string `AV`, in font units. [Core proof cases](../../tests/fixtures/core/proofs.json)

| Source | Kerning on | Kerning off | `check-proof` exit |
| --- | ---: | ---: | ---: |
| Original Regular and Bold | 592 | 656 | 0 |
| Only the Bold kern changed | 624 | 656 | 4 |

HarfBuzz independently reproduced all four advances from the exported TTFs.
The repository’s separate Arabic fixture also passed its glyph placement and reference-pixel checks for a fatha on joining behs.
These cases demonstrate a useful unattended task with a known answer.
Judging whether new spacing reads well across unfamiliar words is a different experiment. [HarfBuzz utilities](https://harfbuzz.github.io/utilities.html) · [Arabic proof case](../../tests/fixtures/arabic/proofs.json) · [Spacing trial and its limits](../guides/AGENT-SPACING.md#example-proof-sheet)

## Working from a shell

An agent with a checkout can discover a subcommand through `--help`, pass a file or JSON on stdin, filter a report locally, and save the successful invocation in the project’s build.
It can also talk directly to an explicitly selected live Unix editor with `runebender agent call NAME --session SOCKET --args-file -`.
A chat client without a shell can use MCP to discover operations and receive structured results and proof images.
Both adapters should call the same typed Rust operation in process, with the same targeting, edit validation and result semantics. [CLI dispatch](../../src/application/cli/agent_commands.rs) · [MCP tools and resources](https://modelcontextprotocol.io/specification/2025-06-18/server/tools)

For a shell-only edit trial, the agent copied the Arabic fixture, read the revision of `beh-ar.init`, and piped a typed `set_anchor` edit to `propose_edits` to raise its top anchor by 24 font units.
The foreground revision stayed the same until the agent installed the proposal on the copy.
After installation, `check-proof` reported that the fatha’s vertical offset in **بَب** had moved from 320 to 344.
The glyph sequence and advances stayed the same, and the rendered word differed from the approved reference image.
This exercised source inspection, an actual edit and verification in context using the existing executable. [Arabic fixture](../../tests/fixtures/arabic/proofs.json) · [Typed edits](../../src/font/edit_batch.rs)

**Fix target selection before promoting the CLI.**
On the two-master Core fixture, `info` asks the caller to open the editor, while the disk tool `project_info` already lists both masters.
Reading Bold A with `master: 1` returns the correct 672-unit advance but also `source_id: 0`, because the glyph reader reopens the selected UFO on its own.
Passing that ID to the family’s `spacing-scan --source 0` selects Regular.
Accept one unambiguous family-scoped source selector throughout and return it on every relevant result.
Give an explicit file or session target precedence over environment defaults.
Today the inherited `RUNEBENDER_LIVE_SESSION` can redirect even an explicit `agent call --font`.
Test both cases by feeding the output of one command directly to the next. [File and session selection](../../src/application/cli/agent_commands.rs) · [Family spacing scan](../../src/application/cli/font_commands.rs)

**Design for the cost of the whole task.**
On this checkout, requesting all disk tool contracts returns 54,886 bytes for 12 tools, their contracts and the agent prompt.
Offer per-command help with a runnable example and let an agent request one schema when it needs to construct an edit batch.
Give `info` the family and axes, let a glyph query select metrics or geometry for a list of glyphs, and let an ad hoc text proof accept the literal word, direction, language, features and axis location.
Read a family once per batch and reuse the compiled snapshot for multiple words or locations.
Return small, versioned JSON by default in machine mode, send progress to stderr, and return paths for large images and outlines with the option to request detail.
Accept complex edits from a file or stdin, validate the whole batch before applying it and return enough detail to recover from a stale revision or unsupported operation.
The shell can handle iteration and filtering while Runebender owns font semantics such as moving a sidebearing with its anchors and components. [Existing stdin and result handling](../../src/application/cli/agent_commands.rs) · [Selectable JSON fields in GitHub CLI](https://cli.github.com/manual/gh_help_formatting)

For example, the following proposed command would answer a typesetter’s question in one call.
The JSON would give glyphs, advances and mark offsets, and the PNG would show the same run.

```sh
runebender shape Family.designspace --text 'بَب' --at wght=550 \
  --direction rtl --script arab --language ar --image word.png --json
```

There is little reason to predict an inherent speed advantage for either transport.
In Mario Zechner’s comparison on three terminal-control tasks, the equivalent CLI and MCP interfaces both completed every trial and MCP was faster in that setup.
MCP clients can also defer discovery and filter intermediate data before presenting it to the model.
For Runebender, give both routes the same model, fixtures and briefs.
Ask each to identify the correct master, repair a planted mark-placement error, and deliver a candidate with a word proof.
Score the font and artifact first, then compare time, tool calls, retries and tokens consumed per successful job. [Terminal agent comparison](https://mariozechner.at/posts/2025-08-15-mcp-vs-cli/) · [Programmatic MCP tool use](https://www.anthropic.com/research/code-execution-with-mcp)

## Decisions to make now

1. **Release the headless runner alongside the editor.**
   Keep the Rust `Project`, strict compiler and proof engine as the shared implementation behind the editor, CLI and MCP.
   Start with `info`, `compile` and `check-proof` on a clean Linux CI machine.
   Publish a versioned executable with a checksum and one working example using the Core fixture.
   Placement checks should run with no display, GPU or model installed.
   Advertise optional renderers separately so a client requesting pixel checks can detect a missing dependency before starting. [Cargo targets](../../Cargo.toml) · [Project proof requirements](../guides/PROJECT-PROOFS.md)

2. **Give callers a complete job with a small, versioned result.**
   Start by extending `check-proof` to write the font, report and any requested images from one strict compiled snapshot.
   Today `compile` and `check-proof` each load and compile the source independently.
   A saved result should name the input digest, compiler and renderer when used, proof recipe, output digest and failing cases.
   A caller can then verify that the font it delivers is the one Runebender checked.
   Use the same request and result from shell and MCP, and keep the existing low-level tools available for unusual edits.
   Test whether a new client can finish the ordinary job from a brief description and an example. [Compile command](../../src/application/cli/font_commands.rs) · [Proof command](../../src/application/cli/proof_check.rs) · [Existing proof metadata](../../src/automation/agent_proof.rs) · [Agent tool evaluation](https://www.anthropic.com/research/writing-tools-for-agents)

3. **Make a proposed change outlive its session.**
   For editing jobs, capture a named source revision, stage edits on a detached copy and return the editable candidate, a scoped change record and before/after word proofs.
   Capture project-supplied design rules such as approved widths or frozen glyphs with the job so a later reviewer knows what the agent was asked to preserve.
   The existing worker export already handles relative feature includes and preserved UFO payloads, but deliberately strips the named task’s proposal.
   Reuse the underlying staged export for a candidate with the intended edits present.
   Publish a completed manifest only when its artifacts are readable, and let an exact retry retrieve that result by job ID.
   Reuse of that ID with different inputs should report a conflict.
   Recheck the source and affected dependencies before applying to a live project, then apply the reviewed change as one undo step.
   A stale result should still open for comparison. [Detached source export](../../src/font/project/save_as.rs) · [Design context](../../src/automation/context.rs) · [Workflow follow-up](../BACKLOG.md#agent-and-model-workflows)

4. **Design the human handoff around the word.**
   A person coming from a layout app should first see their own text, weight and feature settings, with the difference highlighted.
   From that word they should be able to reach the affected glyph, anchor or kerning pair and keep drawing.
   Native Agent Proof already compares words for a single proposed glyph.
   Extend that interaction to a saved result with several related changes, then let the browser open the same result for lightweight review.
   Prioritize a proof that can travel with the font over requiring two live editors to share a connection. [Current Agent Proof workflow](../guides/AGENT-SPACING.md#review-a-proposed-change-in-the-editor) · [Browser source handling](../../web/README.md)

Keep model selection in the calling application.
A layout assistant, a local model and a CI script can all request the same deterministic proof.
For a later hosted service, start with the built-in operations and a caller-owned output directory.
The present external-worker contract runs trusted local programs.
Running uploaded jobs for unrelated users would require isolated workers and host-enforced access to inputs, outputs and source writes. [Worker contract](../development/WORKER-CONTRACT.md) · [Existing tool effects](../../src/automation/tool_contracts.rs)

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
If the chief failure is poor judgment, improve the evidence and evaluation corpus before adding more generators or parallel agents. [Existing Virtua experiments](../guides/AGENT-SPACING.md#an-initial-bounded-trial)

The same contract would support a more creative brief such as “draw two alternate R legs for this title and keep the advance.”
Each candidate could carry its contours, source revision and proof in the title alongside the original.
The designer could choose one, redraw a terminal, and carry the editable result into the next round.
