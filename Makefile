with_protoc = PROTOC="$$(python3 scripts/locked_protoc.py)" && export PROTOC &&

help:
	@printf '%-46s %s\n' \
		'make help' 'List available commands' \
		'make install' 'Install the runebender command with Cargo' \
		'make run FONT=path/to/Font.designspace' 'Run the development build' \
		'make run-release FONT=path/to/Font.designspace' 'Run the release build'

install:
	$(with_protoc) cargo install --path . --locked

run:
	$(with_protoc) cargo run --locked -- $${FONT:+"$$FONT"}

run-release:
	$(with_protoc) cargo run --release --locked -- $${FONT:+"$$FONT"}

.PHONY: help install run run-release
