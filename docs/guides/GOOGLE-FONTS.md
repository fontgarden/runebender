# Prepare a Google Fonts family

Open a family repository, its `sources/` folder, or its gftools `config.yaml` in Runebender to edit the first source listed in the configuration.
Use File → Open to edit another source, for example the italic designspace in a split family.
The editor resolves source paths beneath the configuration directory and keeps builder recipes as data while opening and editing.

## Editing a Glyphs project

Start with a clean branch and a baseline build using the family’s own recipe.
Prefer an existing `.glyphspackage` for reviewable changes.
The desktop editor creates a sibling UFO working copy when opening a Glyphs source.
The first successful write-back keeps the original as a backup.
A single-file save can reformat the entire source and upgrades Glyphs 2 to Glyphs 3.
Before publishing the staged source, Runebender reopens it and checks the master and instance coordinates against the declared axes.
An unrelated width edit keeps a negative Glyphs winDescent in the source while the working UFO uses its unsigned magnitude.
Keep the working copy and backup out of a source commit unless the project deliberately adopts them.

When an exported Glyphs master layer or projected intermediate layer cannot be converted, opening, QA and native export stop before publishing a partial family.
Repair the reported source glyph or component in the original source before retrying.

For coordinate edits, the writer tracks native attributes on paths and nodes.
If an edit makes those records or hint references ambiguous, write-back stops and reports the working copy’s path.
Retain that copy until you have recovered the edits.
Use Save As for an independent UFO copy when adding masters that cannot be merged into the original Glyphs source.

Before submitting an edit, review the source diff, reopen the result in the originating editor and rebuild using the same recipe as the baseline.
Compare character coverage, axis ranges, named instances, metrics and representative shaping across the designspace.
Inspect marked text and joining behavior in the scripts the family supports.

## Checking sources and binaries

Expand the **QA** section in the font overview to check the current edits in the background and see findings for the checked revision.
On desktop, Runebender runs the separately installed `fontspector` CLI (`cargo install fontspector --locked`) offline alongside Runebender's source and binary preflight checks.
In the browser, Runebender lazily loads a dedicated WebAssembly Fontspector worker on demand when a Fontspector profile is run.

```sh
runebender qa sources/Family.designspace
runebender qa fonts/variable/Family.ttf --profile opentype --glyphset GF_Latin_Core
runebender qa sources/config.yaml --profile googlefonts --fail-on warn --json
```

The Fontspector profiles run offline with `--skip-network`.
Use `--profile googlefonts`, `universal`, or `opentype` to select the Fontspector profile, or `--profile preflight` to run only Runebender's built-in checks without Fontspector.
Use `--fontspector` to include the standalone `fontspector` JSON report.
Run the profile on the published binary paths to include their actual filenames and neighboring family metadata.
The JSON report includes a `passed` field, check identifiers, and findings per source.
The default `--fail-on fail` exits with code 4 when a check fails or errors.
Use `--fail-on warn` to treat warnings as failures too.
The command prints the report in either case. [Google Fonts QA guide](https://googlefonts.github.io/gf-guide/qa.html)

To export and check a configured family in one command, run:

```sh
runebender export --config sources/config.yaml --out build --qa --json
```

Runebender checks the staged TrueType binaries with the Google Fonts Fontspector profile.
A completed report with failures still publishes the binaries for inspection and exits with code 4.
In the desktop Export Font panel, enable Google Fonts QA to see the failure and warning counts for the exported binary.

Use the live or saved-file MCP tool `google_fonts_qa` (or local Chat) for the same built-in report.

```sh
runebender gf-config sources/config.yaml --out sources/config-review.yaml
runebender gf-build sources/config.yaml
```

`gf-config` prints normalized YAML and can write a new sibling configuration without overwriting an existing file.
It keeps additional settings such as STAT definitions and builder recipes.
Install `gftools` on PATH for `gf-build`, which runs the explicitly selected configuration against the saved sources.
The builder follows the source list, family name, axis order, output format switches, output paths, and custom recipe settings in that file.
Use the build command with configurations you trust, since custom gftools recipes can execute local programs. [gftools Builder reference](https://github.com/googlefonts/gftools/blob/main/docs/gftools-builder/README.md)

```sh
runebender export --config sources/config.yaml --out fonts-native
```

Native family export compiles variable TrueType fonts, single-source static fonts, and static fonts at named Designspace instances.
Set `buildWebfont: true` to put WOFF2 companions in the `webfonts` directory.
For variable-only export, set `buildStatic: false`.
For a Designspace with cross-axis mappings, use a named or coordinate-based static compilation or a static-only native family export.
Runebender keeps the authored location for style naming and applies the remapped location to the static outlines, metrics and feature rules.
Opening these Designspaces for editing or compiling them as variable families requires separate support.
For static TrueType, set `buildOTF: false`, `buildWebfont: false`, and `autohintTTF: false`.
The output directory must be new, and the command publishes it after every selected font compiles successfully.
Use the installed builder for CFF, autohinting, custom STAT, and recipe operations.
Native export refuses unrecognized configuration keys, including `includeSubsets`, before creating the output directory.
Use `runebender gf-build` with the original configuration for those projects.
Runebender preserves legacy Designspace source copy flags and per-instance info and kerning markers for external builders.

For variable components, use `runebender compile Family.designspace --out Family.ttf --varc`.
When component lists differ between sources, the default source supplies the list between authored locations.
An exception applies at the source's exact normalized coordinates on every axis sampled by that glyph, to OpenType F2Dot14 precision.
A component present in every source keeps its interpolated placement.
Changing lists must have unique references within each source and agree on the relative order of shared references.
