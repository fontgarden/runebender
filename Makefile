# Run the editor from this checkout.
#
#   make desktop
#   make run FONT=path/to/Font.designspace
#   make run-release FONT=path/to/Font.designspace
#   make preview-transformations

FONT ?=

# Development build with the parallel front end of the nightly compiler.
# It compiles fast, and the editor runs slowly.
.PHONY: run
run:
	RUSTFLAGS=-Zthreads=8 cargo +nightly run -- $(FONT)

# Optimized build for this machine: the `performance` profile in Cargo.toml and the
# instruction set of the local processor.
# The first build takes several minutes, and the binary may not run on another processor.
.PHONY: run-release
run-release:
	RUSTFLAGS="-C target-cpu=native" cargo run --profile performance --locked -- $(FONT)

# Build the desktop executable with the pinned toolchain, without launching it.
.PHONY: desktop
desktop:
	cargo build --locked --bin runebender

# Capture the same editor with an empty point selection and with both contours selected.
PREVIEW_DIR ?= output/panel-previews
.PHONY: preview-transformations
preview-transformations: export CARGO_BUILD_JOBS ?= 2
preview-transformations: export RUNEBENDER_THEME = gray
preview-transformations: export RUNEBENDER_SIZE = 1280x860
preview-transformations: export RUNEBENDER_GLYPH = zero
preview-transformations: export RUNEBENDER_EXPAND = Transformations
preview-transformations: export RUNEBENDER_COMMAND_LAYOUT = 1
preview-transformations: capture = cargo run --locked --bin runebender -- tests/fixtures/core/Core.designspace
preview-transformations:
	mkdir -p "$(PREVIEW_DIR)"
	env -u RUNEBENDER_SELECTALL RUNEBENDER_SCREENSHOT="$(PREVIEW_DIR)/transformations-empty.png" $(capture)
	env RUNEBENDER_SELECTALL=1 RUNEBENDER_SCREENSHOT="$(PREVIEW_DIR)/transformations-selected.png" $(capture)
