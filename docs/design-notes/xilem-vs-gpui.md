# Why Runebender Uses Xilem Instead of GPUI

Runebender was previously built on GPUI before moving back to the full Linebender stack (Xilem, Masonry, Vello, Kurbo, and Parley).
People ask why we made that trade, especially because GPUI makes it faster to build a polished native desktop interface out of the box.
This note records the concrete engineering reasons behind the choice, the real cost we pay for it today, and our long-term plan for making Xilem feel as refined as the best native design tools.

## Where GPUI genuinely shines

GPUI was engineered by Zed Industries to power a fast, dense, GPU-accelerated code editor.
Its retained element tree, Tailwind-like layout chaining, built-in scrolling/docking ergonomics, and community component kits make it much easier to assemble attractive desktop panels quickly.
If Runebender were a native-only code editor or terminal workspace, GPUI would be a very strong default.

## The honest cost of choosing Xilem today

Choosing Xilem and Masonry is not free.
Masonry is intentionally an unopinionated widget foundation, and Xilem is still maturing rapidly.
In our December 2026 design-system audit, Runebender carried roughly 8,900 lines of custom workaround widgets and controls across 25 files to cover missing primitives:

- No first-class popup/context-menu layer views or window-level shortcut host (`menu_shell.rs`, `context_menu.rs`, `shortcuts.rs`).
- No `flex-wrap` container, single-edge borders, or native hidden-scrollbar policy (`scroll_viewport.rs`, `quiet_split.rs`).
- Missing widget ergonomics like `TextInput` theme-rebuild color forwarding and placeholder typography (`input_typography.rs`), `Prose` font setters (`selectable_text.rs`), and gesture start/end hooks on sliders (`gesture_slider.rs`).
- Rust type-system friction: 90 `.boxed()` type-erasure calls, a 16-child tuple limit in view stacks, and extra care around trait-recursion depth.

We track every workaround and upstream PR candidate in [upstream work](../upstream/README.md) so the gap stays visible and shrinking.

## Five reasons Runebender still chooses the Linebender stack

### 1. A font editor is a vector CAD and typography engine, not a text-buffer editor

Runebender's core surface is interactive cubic, quadratic, and hyperbezier outline drawing alongside OpenType shaping and variable interpolation.
In the Linebender and Fontations stack, the entire pipeline speaks the same native types:

- **Kurbo** drives both the headless font engine's Bézier geometry and the interactive canvas.
- **Vello** renders vector outlines, thickness heat-maps, curvature combs, and UI chrome through the same GPU/CPU imaging pipeline.
- **Parley**, **Skrifa**, and **HarfRust** align UI text and live shaping with Google Fonts' Rust compiler (`fontc`).

Staying on one unified vector and text stack eliminates conversion boundaries between the font engine and the drawing canvas.

### 2. One codebase for native desktop and browser WebAssembly

Runebender ships both a native desktop editor (macOS, Linux, Windows) and a [WebAssembly browser editor](../../web/README.md) compiled from the **same Xilem and Masonry widget tree**.
The browser build opens editable multi-master fonts, compiles previews, exports TrueType and WOFF2, runs embedded offline Fontspector QA, and passes Playwright accessibility and rendering checks across Chromium, Firefox, and WebKit.
That single-codebase web story is essential for ChromeOS, zero-install demos, and browser-based Google Fonts workflows.
GPUI is primarily a native desktop framework without a first-party official browser target, so choosing it would force either abandoning the browser editor or maintaining two separate front ends.

### 3. GPUI does not solve AI-agent design consistency

One of Runebender's goals is making the editor safe and predictable for semi-technical type designers working with AI coding agents (Antigravity, `agy`, Gemini CLI, and local Gemma models).
A common misconception is that a more ergonomic styling API solves inconsistent margins and spacing.
In practice, expressive Tailwind-style builder chains (`div().flex().px_2().gap_1().rounded_md()`) give AI agents *more* degrees of freedom to invent slightly different spacing on every panel.

What actually makes an interface AI-friendly is a **closed, theme-driven declarative grammar** — inspired by headless, schema-first design systems like [ui-sdk.dev](https://ui-sdk.dev/) — where:

- Spacing, density, typography, and color rules live in the theme file rather than scattered across view code.
- Sections, groups, and rows are typed primitives (`PanelSection`, `Group`, `Row`) so double-inset panels or arbitrary pixel literals fail at compile time or in `syn` AST tests (`tests/checks/design_system.rs`, `tests/checks/panel_vocabulary.rs`).

You have to build that design-system discipline regardless of whether the underlying toolkit is GPUI, Xilem, or the browser DOM.

### 4. Headless pixel, layout, and accessibility testing with zero `unsafe`

Masonry's `TestHarness` lets Runebender mount the real editor widget tree in headless Rust unit tests — verifying theme hot-swaps pixel-for-pixel, rail overflow at exact widths, idle-rebuild zero-invalidation, AccessKit trees, and machine-readable panel layout dumps (`RUNEBENDER_PANEL_LAYOUT=1`) directly in CI.
At the same time, Runebender enforces `unsafe_code = "forbid"` across the entire native workspace, browser workspace, compatibility adapter, and fuzz package.

### 5. Permissive ecosystem and long-term leverage

Linebender, Fontations (`fontc`/`skrifa`/`harfrust`), and Runebender all share `Apache-2.0 OR MIT` licensing and overlapping contributors across Rust graphics and typography.
Investing in Xilem and Masonry compounds across the whole open-source Rust typography ecosystem rather than coupling Runebender to a single editor vendor's internal framework.

## The long-term plan: upstream primitives + a reusable design kit

Rather than maintaining a heavy Xilem fork (our fork is kept to three tiny commits totaling 78 lines) or waiting passively for Xilem to become an opinionated design system, Runebender follows a two-track strategy:

1. **Contribute unopinionated foundations upstream to `linebender/xilem`**: Upstream `TextInput` color/placeholder forwarding, `Portal` scrollbar policies, `Split` chrome toggles, `Prose` font setters, `FlexWrap`, and popup-layer APIs so thousands of lines of workaround widgets disappear permanently.
2. **Evolve Runebender's design layer into a clean, `ui-sdk.dev`-inspired kit on top of Xilem**: Move layout rhythm and typography into `.theme.toml`, complete the declarative `Row` vocabulary, enforce spacing/alignment invariants in AST and `TestHarness` tests, and eventually extract the decoupled token, state, control, and recipe layer into a standalone workspace crate (`crates/runebender-ui`) reusable by other Xilem applications.

The short-term work is making Runebender look and feel crisp, calm, and exact today.
The long-term payoff is owning a vector-native, browser-capable, AI-ready Rust design system built on shared open foundations.
