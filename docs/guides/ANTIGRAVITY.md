# Try Gemini with Runebender in Google Antigravity

Antigravity runs Gemini and calls Runebender's MCP tools to read the open font, measure glyphs, and stage proposals for review in the native editor.
The same setup serves the Antigravity App and its `agy` CLI on macOS and Linux.

## Prepare the editor

Install Runebender from this checkout.
Make sure Cargo's bin directory, usually `~/.cargo/bin`, is on your `PATH`.

```sh
cargo install --path . --locked
runebender mcp --install antigravity --dry-run
```

## Connect Antigravity

Once you have the Antigravity CLI, sign in with your preferred Google account and select a Gemini model available to you.
Register the standard Runebender MCP server.

```sh
runebender mcp --install antigravity
```

The command registers `runebender mcp --live` using the installed executable's absolute path in `~/.gemini/config/mcp_config.json`.
In the App, open **Customizations** and check the installed MCP servers.
In the CLI, start `agy` in the font project and use `/mcp` to check the connection.
The server should offer `spacing_scan` and `editor_review`.
If either is missing, check the configured executable and reload the server.
[Google MCP setup](https://antigravity.google/docs/mcp)

## Gemini CLI and proof files

The `gemini-cli` installer target registers the server in `~/.gemini/settings.json`.
Use `antigravity-desktop` for an app installation configured to read `~/.gemini/antigravity/mcp_config.json`.
The `antigravity` target uses Google's documented shared path for current App and CLI releases.
[Gemini CLI MCP docs](https://github.com/google-gemini/gemini-cli/blob/main/docs/tools/mcp-server.md)
[Antigravity MCP docs](https://antigravity.google/docs/mcp)

Create a private folder and preview the settings change before enabling the core toolset and proof file exports.

```sh
mkdir -p -m 700 ~/Runebender/proofs
runebender mcp --install gemini-cli --toolset core --proof-output-dir ~/Runebender/proofs --dry-run
runebender mcp --install gemini-cli --toolset core --proof-output-dir ~/Runebender/proofs
```

To expose the bundled skills to Gemini CLI or the shared Antigravity CLI skills folder, copy them from this checkout.
The command preserves existing customized files.

```sh
mkdir -p ~/.gemini/skills
cp -Rn skills/runebender* ~/.gemini/skills/
```

## Test one spacing proposal

Open a disposable copy of the Core fixture with the prepared native editor.
Run these commands from the Runebender checkout.

```sh
trial=$(mktemp -d)
cp -R tests/fixtures/core "$trial/core"
runebender "$trial/core/Core.designspace"
```

In Antigravity, try this read-only request first.

> Use the Runebender tools to connect to the open Runebender Core Fixture. Select Regular and measure capital A. Tell me its left and right sidebearings and its advance.

The expected measurements are 64 units on each side and an advance of 640.
Then ask for a spacing proposal.

> Add 8 units to the left sidebearing of that same A and keep its right sidebearing. Show me AVATAR and BAR in Agent Proof and wait for my decision.

The native editor should show Working and Proposal side by side.
Ask for the measurements of both versions.
The proposal should measure 72 left, 64 right, and 648 advance, with Working still at 64, 64, and 640.
Choose **Discard proposal** to finish the trial.
For a real-world spacing scan and a blinded visual test, see the [Virtua Grotesk spacing walkthrough](AGENT-SPACING.md).
