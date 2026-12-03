# Prepare a Google Fonts family

Open a family repository, its `sources/` folder, or its gftools `config.yaml` in Runebender to edit the first source listed in the configuration.
Use File → Open to edit another source, for example the italic designspace in a split family.
The editor resolves source paths beneath the configuration directory and keeps builder recipes as data while opening and editing.

The Google Fonts QA section in the font overview checks the current edits in the background and shows findings for the checked revision.
The desktop and browser versions check bundled glyphset coverage, interpolation compatibility, OpenType names and metrics, outline readability at the default location, and GDEF and GPOS table readability.

```sh
runebender qa sources/Family.designspace
runebender qa fonts/variable/Family.ttf --glyphset GF_Latin_Core --fontspector
runebender qa sources/config.yaml --json
```

The built-in report works offline.
Install Fontspector on PATH and add `--fontspector` for its full `googlefonts` profile with network checks disabled.
Run the profile on the published binary paths to include their actual filenames and neighboring family metadata.
The JSON report includes a `passed` field, check identifiers, and findings per source.
A failed check exits with code 4 and still prints the report. [Google Fonts QA guide](https://googlefonts.github.io/gf-guide/qa.html)

Use the saved-file MCP tool `google_fonts_qa` for the same built-in report.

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
For static TrueType, set `buildOTF: false`, `buildWebfont: false`, and `autohintTTF: false`.
The output directory must be new, and the command publishes it after every selected font compiles successfully.
Use the installed builder for CFF, autohinting, custom STAT, and recipe operations.
