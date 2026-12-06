# Runebender integration tests

Start with the folder that matches the behavior you changed.

| Folder | Coverage | Example command from the repository root |
| --- | --- | --- |
| [font/](font/) | Outline edits, undo, interpolation, and source preservation | `cargo test --locked --test variable_project` |
| [compilation/](compilation/) | Variable fonts, OpenType features, and shaping | `cargo test --locked --test variable_compile` |
| [cli/](cli/) | Commands, exit codes, and output files through the real executable | `cargo test --locked --test cli` |
| [agent/](agent/) | Agent edits, MCP sessions, and the live editor | `cargo test --locked --test live_fixture` |
| [checks/](checks/) | Architecture, UI conventions, and documentation checks | `cargo test --locked --test architecture_map` |
| [evals/](evals/) | Deterministic agent evaluations and an opt-in live-model test | `cargo test --locked --test ai_evals` |

The `[[test]]` entries in [Cargo.toml](../Cargo.toml) map target names to files.
Run the full integration suite with `cargo test --locked --tests`, or append a test name to filter a single target.
See the [contributor guide](../docs/CONTRIBUTING.md#native-test-prerequisites) for full-font fixtures and platform prerequisites.

[Fixtures](fixtures/) holds test fonts and other input files, including inputs used by unit tests under `src/`.
[Support](support/) holds helpers shared by integration suites.
Keep unit tests beside the code they exercise.
