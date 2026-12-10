# Runebender in the Google Ecosystem

Runebender is built to work cleanly across the [Google Fonts](https://googlefonts.github.io/) production toolchain and the Gemini, Antigravity, and Gemma open-weight model ecosystem.
Use [Prepare a Google Fonts family](GOOGLE-FONTS.md) for CLI build commands, [Antigravity walkthrough](ANTIGRAVITY.md) for MCP client setup, and [Local models](LOCAL-MODELS.md) for local Gemma configuration.

## Why Runebender fits Google engineering and Google Fonts

- **Permissive licensing**: Runebender is dual-licensed under `Apache-2.0 OR MIT`, whereas Fontra (`fontra.xyz`) and Counterpunch (`counterpunch.space`) are `GPL-3.0`.
- **Safe Rust on the Fontations stack**: The native workspace, `crates/nufo`, `web/`, `web/compat`, and `fuzz/` enforce `unsafe_code = "forbid"` and build directly on `fontc`, `fontir`, `fontbe`, `fea-rs`, `harfrust`, `skrifa`, and `write-fonts`.
- **One engine across four surfaces**: The same core library powers the native desktop editor (macOS, Linux, Windows), the Wasm browser editor, the headless CLI, and the MCP server.
- **Large-family scaling**: At 16,000 glyphs across two masters, release preview snapshots run in ~80 ms and incremental journaled GLIF saves run in ~51 ms (down from ~2.8 s for whole-UFO rewrites).
  Document I/O and coalescing live layout run on isolated background workers so the UI thread stays responsive during edits and saves.

## Google Fonts production capabilities

- **Offline Fontspector QA**: The desktop editor, CLI (`runebender qa`), and MCP (`google_fonts_qa`) use the standalone Fontspector executable.
  The browser editor loads the Fontspector Wasm module when running a Fontspector profile.
  The `preflight` profile runs Runebender's built-in checks on every platform.
  Findings remap compiled production glyph names and unambiguous codepoints back to editable source glyph names so designers can click directly from a QA finding into the glyph canvas.
- **Google Fonts glyphsets**: `assets/data/gf-glyphsets.json` powers sidebar filters and `cmap`-based coverage checks across Latin, Arabic, Cyrillic, Greek, Phonetics, and TransLatin sets.
- **Source formats and `gftools` config**: Runebender opens and saves UFO and Designspace sources with exact-byte preservation, opens `sources/config.yaml` (`gftools builder`) family repos, and supports guarded `.glyphspackage`/`.glyphs` import and structural write-back (export flags, production names, GDEF categories, vertical advances, inline and external features, master metrics, axes, Virtual Masters, instances, and brace/bracket layers).
- **Production compilation and export**: Export separates preview options from production TrueType and WOFF2 output, honors `public.postscriptNames`, compiles authored UFO OpenType table metadata (`OS/2`, `gasp`, `head`, `vhea`/`vmtx`/`VORG`), exports named static instances with RIBBI/OS/2 metadata and materialized Designspace rules (including static cross-axis mappings), and supports bipolar/intermediate/conditional OpenType `VARC` variable components.
- **Complex scripts and vertical CJK**: Live shaping reuses `fontbe` mark and kerning writers with `harfrust`, supports visual bidi caret navigation and Arabic mark-collision checks, and provides top-to-bottom vertical CJK editing on the glyph canvas as well as CLI/MCP vertical proofs.
- **Third-party notices**: Embedded Fontspector's exact-version notices and MPL-2.0 corresponding source links ship in `web/licenses/fontspector/NOTICE.txt`, linked from the browser footer (`web/index.html`) and bundled into macOS `.app`/`.dmg` resources.

## Gemini, Antigravity (`agy`), and Gemma local models

- **One-command MCP installation**: `runebender mcp --install` supports `antigravity` (`~/.gemini/config/mcp_config.json`), `antigravity-desktop` (`~/.gemini/antigravity/mcp_config.json`), and `gemini-cli` (`~/.gemini/settings.json`), with `--proof-output-dir` and `--toolset core|full` options while preserving existing client settings.
- **Gemini-compatible schemas and toolsets**: Published MCP input and output schemas normalize away `$ref`, `$defs`, `$schema`, `not`, `const`, `prefixItems`, `uniqueItems`, and array-typed `type` unions.
  Use `--toolset core` to expose the curated everyday design and QA toolset (~18–20 tools) for faster, more accurate tool selection on Gemini Flash and local Gemma models.
- **Closed-loop QA with multimodal proofs**: Live MCP and in-editor Chat expose `google_fonts_qa` and `gf_config_inspect` alongside multimodal PNG `proof`, `specimen`, and `review_proof` tools.
  The bundled `skills/runebender-google-fonts-qa/SKILL.md` workflow guides agents to run QA on the live document, inspect failing glyphs visually, propose edits, and re-verify QA before saving.
- **Local Gemma 3 and Gemma 4 support**: `llama-server` supervision automatically pairs `mmproj*.gguf` projectors with non-projector GGUF models, selects 4B models case-insensitively (`gemma-4-E4B`), strips `<thought>`/`<|thought|>`/`<think>` blocks, handles `reasoning_content`, raises multimodal request limits to 8 MiB, and works with Ollama's loopback `/v1` endpoint.

## Enterprise security and supply-chain posture

- **Untrusted font containment**: OpenType `.fea` `include(...)` directives are resolved through a confined `openat(..., O_NOFOLLOW | O_NONBLOCK)` resolver capped in depth, count, and bytes; native Designspace, foreign working copy, Fontra, and `gf_config_inspect` paths reject directory escapes and symlinks.
- **Authenticated local IPC and explicit approval**: Live Unix sockets verify peer UID (`SO_PEERCRED`/`getpeereid`) and a 256-bit constant-time bearer token, block `live.specimen_script` over MCP, fail closed if a graph is uninitialized, and require interactive editor approval bound to exact request payloads and graph digests.
- **Workstation and offline controls**: Embedded QA runs offline, macOS updates honor `RUNEBENDER_DISABLE_UPDATES=1` and MDM `RunebenderDisableUpdates` (plus signed `--without-updates` builds), `train_host` defaults to `None`, `llama-server` receives its key via `LLAMA_API_KEY` rather than argv, and supervised helpers run with cleared environments and full process-tree termination.
- **CI, fuzzing, and release provenance**: GitHub Actions are SHA-pinned, `cargo deny` checks advisories, licenses, bans, and sources on both root and browser lockfiles, `fuzz/` parser harnesses are compile-gated in CI, and `.github/workflows/release.yml` produces deterministic archives with SPDX/CycloneDX SBOMs and GitHub artifact attestations.

## Known limits and remaining work

- **Compiler output formats**: Pinned `fontc` outputs TrueType outlines (TTF and WOFF2); use `runebender gf-build` with `gftools` for CFF/OTF, autohinting, custom STAT, or custom Python builder recipes.
- **Upstream dependencies**: Track the three `eliheuer/xilem` fork commits and `norad`'s `quick-xml >= 0.41` upgrade (`RUSTSEC-2026-0194`, `RUSTSEC-2026-0195`) in [upstream work](../upstream/README.md).
- **Remaining engineering follow-ups**: Continue converting remaining public `Result<_, String>` engine APIs to typed errors, verify authenticated Gemini/Antigravity/Gemma sessions and hosted release attestations end to end, and track open platform items in the [engineering backlog](../BACKLOG.md).
