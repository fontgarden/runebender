with_protoc = PROTOC="$$(python3 scripts/locked_protoc.py)" && export PROTOC &&

# Expand a home-relative font path while preserving spaces in the argument.
with_font = case "$$FONT" in "~/"*) FONT="$$HOME/$${FONT\#??}" ;; esac &&

help:
	@printf '%-46s %s\n' \
		'make help' 'List available commands' \
		'make install' 'Install the runebender command with Cargo' \
		'make run FONT=path/to/Font.designspace' 'Run the development build' \
		'make run-release FONT=path/to/Font.designspace' 'Run an optimized build for local testing'

install:
	$(with_protoc) cargo install --path . --locked

run:
	$(with_protoc) $(with_font) cargo run --locked -- $${FONT:+"$$FONT"}

run-release:
	$(with_protoc) $(with_font) cargo run --profile local-release --locked -- $${FONT:+"$$FONT"}

.PHONY: help install run run-release
