# Why Runebender?

A type designer should be able to ask an agent to find a spacing problem, see the proposed correction in a word, and keep drawing on the same font.
The hard part is agreeing on what the agent saw and what the designer approved.
An extra 16 units beside an `h` is easy to describe, but its effect depends on the neighboring letters, the weight, and which side of the glyph moved.
For an editor built around that exchange, our choice is Rust for the font engine, Linebender for the drawing interface, and open font sources and proofs for the record of the work.

## Why this stack fits the work

**One font engine can answer the designer and the agent.**
Runebender’s Rust library owns the open project, including glyph layers, master identities, edit history, and interpolation.
It builds independently of the window system.
A spacing scan run from the command line can use the same measurement code as a scan requested by an agent through the Model Context Protocol (MCP).
In a trial on a copy of Virtua Grotesk, moving the left side of `h` by 80 units put it first in both scans, with identical measurements and proof sheets.
That agreement makes a finding reproducible when a designer asks where it came from. [Architecture](../ARCHITECTURE.md) · [Spacing trial](../guides/AGENT-SPACING.md#run-a-spacing-scan)

**The drawing surface belongs to the editor on both platforms.**
Kurbo supplies Bézier geometry, Xilem and Masonry describe the interface and handle interaction, and Vello renders the browser scene.
The desktop and WebAssembly builds share the Pen tool and its widgets, so a decision about how a quadratic handle behaves has one implementation to maintain.
The browser already opens editable Regular and Bold masters of Virtua Grotesk, shows their anchors together, and previews weights between them.
This choice costs us engineering time on browser input, accessibility, and graphics recovery.
One payoff is concrete: if the browser loses its GPU, it can replace the rendering surface while keeping the open document and undo history. [Browser implementation and checks](../../web/README.md)

**A design decision can be checked in the font people will use.**
Runebender can compile the source with fontc and shape the resulting OpenType bytes with HarfRust.
The project can keep proof text, axis coordinates, feature settings, and expected glyph positions beside its UFO or Designspace sources.
For example, our Arabic fixture checks that two behs take their joining forms and that the fatha between them has zero advance and lands at the approved offset.
CI checks the compiled result against those expectations and a reference image.
That gives a designer a way to preserve a particular judgment across future edits. [Arabic proof](../../tests/fixtures/arabic/proofs.json) · [Project-owned proofs](../guides/PROJECT-PROOFS.md)

## What this means for AI-assisted type design in 2027

Our bet is that as agents get cheaper at generating alternatives, the scarce resource will be a designer’s attention.
Glyphs already sets a high bar for drawing on the Mac, Fontra puts a font editor in the browser, and Counterpunch demonstrates live shaping and an assistant that writes reusable scripts.
The opportunity for Runebender is to make the decision about each proposed edit quick, informed, and durable, whichever model suggested it. [Glyphs](https://glyphsapp.com/) · [Fontra](https://fontra.xyz/) · [Counterpunch](https://counterpunch.space/)

**Here is what a designer can do today.**
On a copy of Virtua Grotesk Regular, ask a connected agent to add 16 units to the left sidebearing of `h` and preserve the right.
It can read the unsaved glyph, move the outlines, components, and anchors together, and increase the advance by the same amount.
In the native editor’s Agent Proof view, compare *ahead*, *rhythm*, and *which* side by side in the working and proposed versions.
If the new gap breaks the rhythm in *which*, discard the proposal.
If it reads better across the words, accept it in the editor or the connected client, then save.
If the reviewed revision has changed, the client must refresh the comparison before installing it.
This word-level review currently handles one proposed glyph at a time. [Try the spacing review](../guides/AGENT-SPACING.md#review-a-proposed-change-in-the-editor)

**The next test is a whole family under a fixed review budget.**
Give workers small sheets of related cases from one revision, with kerning disabled for the initial spacing pass.
Let each worker return a specific adjustment or flag a case for a closer look.
Have one coordinator collect the proposals, then show the designer the affected words, a few words the workers never saw, and an intermediate weight.
Measure how many genuine faults the designer resolves per hour, how many intentional choices the workers flag, and how much model time the pass consumes.
Paged Latin spacing scans already exist.
Automatic work assignment and evidence that this approach improves subtle spacing across scripts are still ahead of us. [Trial design and current limits](../guides/AGENT-SPACING.md#an-initial-bounded-trial)

Runebender is an experimental editor today.
The browser can edit and export a font, while live agent review relies on the native Unix host.
The strongest reason to invest in this stack is that a designer can already follow one correction all the way from a measurement to a word on screen to an editable source.
The 2027 test is whether that still feels like designing type when the next review contains a hundred suggestions.
