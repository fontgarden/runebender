# Upstream PR review queue

This checklist tracks upstream contributions Runebender wants to make so the owner can review, decide, and author each pull request manually.
Linebender enforces a strict [LLM contribution policy](https://linebender.org/wiki/llm-policy/) summarized in [linebender/README.md](linebender/README.md).
Do not copy prose from these notes into upstream issues, pull requests, or comments.
Every item below links to its technical working file and the local workaround that can be deleted after an upstream merge.

## 1. Linebender pull requests (manual owner review order)

Check upstream `main`, open issues, and Zulip before starting each item.
Follow the eight-step owner workflow in [linebender/README.md](linebender/README.md).

- [ ] **Item 6 — `linebender/xilem`: `TextInput` `ContentColor` forwarding on rebuild & placeholder font**
  - Working file: [xilem-text-input-color-on-rebuild.md](linebender/xilem-text-input-color-on-rebuild.md)
  - Scope: Defect fix with no new public API (`widgets::TextInput` forwards `CaretColor`, `SelectionColor`, and `PlaceholderColor` but not `ContentColor`; placeholder `Label` lacks font family/size/weight).
  - Runebender workaround removed after merge: `src/application/widgets/primitives/input_typography.rs`.
- [ ] **Item 5 — `linebender/xilem`: `Portal` scrollbar visibility option**
  - Working file: [masonry-portal-scrollbar-visibility.md](linebender/masonry-portal-scrollbar-visibility.md)
  - Scope: Maintainer indicated a hide-scrollbar option is welcome on Zulip; can follow the existing `AutoHideScrollBar` property pattern.
  - Runebender workaround removed after merge: most of `src/application/widgets/primitives/scroll_viewport.rs`.
- [ ] **Item 7 — `linebender/xilem`: `prose` font family option (and check `xilem#1857` color behavior)**
  - Working file: [xilem-prose-font-family.md](linebender/xilem-prose-font-family.md)
  - Scope: Discuss in `linebender/xilem#1795` first; verify whether `xilem#1857` overwrites initial `text_color` on `prose`.
  - Runebender workaround removed after merge: `src/application/widgets/primitives/selectable_text.rs`.
- [ ] **Item 10 — `linebender/spline`: update `kurbo` dependency to `0.13`**
  - Working file: [spline-update-kurbo.md](linebender/spline-update-kurbo.md)
  - Scope: Coordinate with Raph Levien first regarding `linebender/spline#28` and any planned crate release.
  - Runebender workaround removed after merge: dual `kurbo_09` dependency in `Cargo.toml` and conversion glue in `crates/runebender_core/src/outline/path/hyper.rs`.
- [ ] **Item 2 — `linebender/xilem`: concentric rounded borders at larger stroke widths**
  - Working file: [masonry-concentric-borders.md](linebender/masonry-concentric-borders.md)
  - Fork commit: `0b0b5e75` (`masonry_core/src/core/widget_paint.rs`, `masonry_core/src/properties/border_width.rs`).
  - Scope: Decide whether to send only the radius-centerline fix or coordinate the background edge with `linebender/xilem#1592`; affects Masonry snapshot PNGs.
- [ ] **Item 4 — `linebender/xilem`: optional hidden splitter bar on `Split`**
  - Working file: [masonry-split-without-bar.md](linebender/masonry-split-without-bar.md)
  - Scope: New API option on Masonry `Split` (and focus indicator decision).
  - Runebender workaround removed after merge: `src/application/widgets/primitives/quiet_split.rs` and `src/application/widgets/primitives/quiet_split_widget.rs`.
- [ ] **Item 1 — `linebender/xilem`: forward window `DroppedFile` events**
  - Working file: [xilem-dropped-files.md](linebender/xilem-dropped-files.md)
  - Fork commit: `5a813cb5` (`masonry_winit` and `xilem` driver/window options).
  - Scope: Discuss upstream first, since `winit` 0.31 replaces file-drop events with a positioned drag-and-drop API.
- [ ] **Item 8 — `linebender/xilem`: configurable `desired_maximum_frame_latency`**
  - Working file: [masonry-winit-frame-latency.md](linebender/masonry-winit-frame-latency.md)
  - Scope: Measure latency `1` vs `2` in the fork for stutter and memory savings (~18 MB) before proposing a per-window setter.

## 2. Linebender & graphics watch items (no PR needed yet)

- [ ] **Item 3 — `wgpu` Metal premultiplied alpha (`gfx-rs/wgpu#9922`)**
  - Working file: [wgpu-metal-premultiplied-alpha.md](linebender/wgpu-metal-premultiplied-alpha.md)
  - Action: Already merged upstream in `wgpu#9922`; drop fork commit `881d2dae` once Xilem and `wgpu` release with the fix and verify translucent macOS windows.
- [ ] **Item 9 — `linebender/vello`: fixed bump-buffer sizes (`vello#1861`) and hybrid backend**
  - Working file: [vello-buffer-sizes.md](linebender/vello-buffer-sizes.md)
  - Action: Benchmark `imaging_vello_hybrid` and `wgpu` memory hints before engaging on `vello#1861`.
- [ ] **Performance candidates A–G (`linebender/xilem`)**
  - Reference: [OVERVIEW.md — Performance candidates](linebender/OVERVIEW.md#performance-candidates)
  - Action: Review open upstream issues (`xilem#1562`, `xilem#1556`, `xilem#789`) and discuss redraw/GPU-wait architecture upstream before writing fork code.

## 3. Non-Linebender upstream & dependency candidates

- [ ] **`glyphslib` / `babelfont` (Google Fonts ecosystem): minimal-diff OpenStep plist writing**
  - Context: Runebender currently maintains canonical Glyphs App OpenStep formatting, recursive span-preserving plist patching, and Glyphs 2 single-file in-place patching locally in `crates/runebender_core/src/formats/glyphs_codec.rs` and `crates/runebender_core/src/formats/glyphs_export.rs`.
  - Action: After manual Glyphs App verification of the staged fixtures in `output/glyphs-manual-check/`, evaluate upstreaming canonical OpenStep serialization improvements or lossless write-back hooks to `googlefonts/fontc` (`glyphs-reader`) / `babelfont`.
- [ ] **`block` 0.1.6 (`vaimeai/rust-block` patch)**
  - Context: Pinned in `Cargo.toml` for Metal compatibility.
  - Action: Retire the patch once the Metal dependency stack drops `block` 0.1.6 or upstream publishes a fix.
- [ ] **Personal Git dependencies (`eliheuer/xilem`, `eliheuer/img2bez`, `eliheuer/post-opentype`, `eliheuer/designbot`, `fontgarden/lilufo`)**
  - Action: Drop `eliheuer/xilem` once fork commits `5a813cb5`, `0b0b5e75`, and `881d2dae` land or retire upstream; track crates.io or organization publishing for the remaining crates.
