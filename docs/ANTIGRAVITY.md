# Try Gemini with RuneBender in Google Antigravity

Antigravity runs Gemini and calls RuneBender's MCP tools to read the open font, measure glyphs, and stage proposals for review in the native editor.
The same setup serves the Antigravity App and its `agy` CLI on macOS and Linux.
The included plugin makes RuneBender's seven font workflows available from a font project's own workspace.

## Prepare the editor

From this checkout, build the editor and plugin once.
The build requires the native editor prerequisites and `rsync`.
It writes to `output/antigravity/` and can run before you install Antigravity or sign in to Google.

```sh
make antigravity
./output/antigravity/runebender mcp --install antigravity --dry-run
```

Keep the executable in that location for the test.
The native editor and MCP server will both use it, including when another version of RuneBender is on your PATH.

## Connect Antigravity

Once you have the Antigravity CLI, sign in with your preferred Google account and select a Gemini model available to you.
From the RuneBender checkout, register the server and install the skills.

```sh
./output/antigravity/runebender mcp --install antigravity
agy plugin validate --strict ./output/antigravity/plugin
agy plugin install ./output/antigravity/plugin
```

The first command registers the executable's absolute path in `~/.gemini/config/mcp_config.json`.
The plugin supplies the workflow instructions and starter prompts.
In the App, open **Customizations** and check the installed MCP servers and plugins.
In the CLI, start `agy` in the font project and use `/mcp` to check the connection.
The server should offer `spacing_scan` and `editor_review`.
If either is missing, check the configured executable and reload the server.
[Google MCP setup](https://antigravity.google/docs/mcp) · [Google plugin guide](https://antigravity.google/docs/build-plugins/)

## Test one spacing proposal

Open a disposable copy of the Core fixture with the prepared native editor.
Run these commands from the RuneBender checkout.

```sh
trial=$(mktemp -d)
cp -R tests/fixtures/core "$trial/core"
./output/antigravity/runebender "$trial/core/Core.designspace"
```

In Antigravity, try this read-only request first.

> Use the RuneBender tools to connect to the open Runebender Core Fixture. Select Regular and measure capital A. Tell me its left and right sidebearings and its advance.

The expected measurements are 64 units on each side and an advance of 640.
Then try the spacing skill.

> Use the RuneBender spacing skill on that same A. Add 8 units to its left sidebearing and keep its right sidebearing. Show me AVATAR and BAR in Agent Proof and wait for my decision.

The native editor should show Working and Proposal side by side.
Ask for the measurements of both versions.
The proposal should measure 72 left, 64 right, and 648 advance, with Working still at 64, 64, and 640.
Choose **Discard proposal** to finish the trial.
For a real-world spacing scan and a blinded visual test, see the [Virtua Grotesk spacing walkthrough](AGENT-SPACING.md).
