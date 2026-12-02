# Build, run, and preview the editor from this checkout.

.DEFAULT_GOAL := help

FONT ?=
panel_previews := preview-transformations preview-coordinates

# These targets run commands even when a file has the same name.
.PHONY: help install run run-release antigravity $(panel_previews)

help:
	@printf '%-46s %s\n' \
		'make help' 'List available commands' \
		'make install' 'Install the runebender command with Cargo' \
		'make run FONT=path/to/Font.designspace' 'Run the editor with the nightly toolchain' \
		'make run-release FONT=path/to/Font.designspace' 'Run an optimized local build' \
		'make antigravity' 'Build the editor and package the Antigravity integration' \
		'make preview-transformations' 'Capture the Transformations inspector' \
		'make preview-coordinates' 'Capture the Coordinates inspector'

# Development build with the parallel front end of the nightly compiler.
# It compiles fast, and the editor runs slowly.
run:
	RUSTFLAGS=-Zthreads=8 cargo +nightly run -- $(FONT)

# Optimized build for this machine: the `performance` profile in Cargo.toml and the
# instruction set of the local processor.
# The first build takes several minutes, and the binary may not run on another processor.
run-release:
	RUSTFLAGS="-C target-cpu=native" cargo run --profile performance --locked -- $(FONT)

install: export CARGO_BUILD_JOBS ?= 2
install:
	cargo install --path . --locked --bin runebender

# Build a matched native editor/MCP server and assemble the Google client skills.
antigravity: export CARGO_BUILD_JOBS ?= 2
antigravity:
	cargo build --locked --bin runebender
	mkdir -p output/antigravity/plugin
	install -m 755 target/debug/runebender output/antigravity/runebender
	install -m 644 integrations/antigravity/plugin.json output/antigravity/plugin/plugin.json
	rsync -a --delete skills/ output/antigravity/plugin/skills/

# Capture the same editor with an empty point selection and with both contours selected.
PREVIEW_DIR ?= output/panel-previews
$(panel_previews): export CARGO_BUILD_JOBS ?= 2
$(panel_previews): export RUNEBENDER_THEME = gray
$(panel_previews): export RUNEBENDER_SIZE = 1280x860
$(panel_previews): export RUNEBENDER_GLYPH = zero
$(panel_previews): export RUNEBENDER_PANEL_LAYOUT = 1
preview-transformations: export RUNEBENDER_EXPAND = Transformations
preview-coordinates: export RUNEBENDER_EXPAND = Coordinates
$(panel_previews): capture = cargo run --locked --bin runebender -- tests/fixtures/core/Core.designspace
$(panel_previews): preview-%:
	mkdir -p "$(PREVIEW_DIR)"
	env -u RUNEBENDER_SELECTALL RUNEBENDER_SCREENSHOT="$(PREVIEW_DIR)/$*-empty.png" $(capture)
	env RUNEBENDER_SELECTALL=1 RUNEBENDER_SCREENSHOT="$(PREVIEW_DIR)/$*-selected.png" $(capture)
