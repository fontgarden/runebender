# Releasing Runebender

For the complete human-operated procedure, including Keychain setup, private-key backups, GitHub drafts, and website deployment, follow [the manual macOS release guide](guides/MANUAL-MACOS-RELEASE.md).

Runebender `0.1.0-alpha.2` was published on December 14, 2026 as an Apple Silicon macOS prerelease.
The canonical repository is [fontgarden/runebender](https://github.com/fontgarden/runebender).
It was transferred from `eliheuer/runebender-xilem`; keep the old path unused so its redirects continue to work.

## Public DMG names

Starting with alpha.2, publish `Runebender-<version>.dmg` without platform, architecture or signing suffixes.
The longer alpha.1 name below is historical and must stay available for existing links.

## Shipped alpha.1

- [Public release and notes](https://github.com/fontgarden/runebender/releases/tag/v0.1.0-alpha.1), built from `f4ad9e3a39be1f45f96615a7b729a8efb3d09248` in a clean checkout.
- Bundle build number: `1`.
- Artifact: `Runebender-0.1.0-alpha.1-macos-apple-silicon-notarized.dmg`.
- SHA-256: `2818eb2d02e9ee920020510675ad43ca175608b3e09115ce9e1f3d4773a73622`.
- [Downloads](https://runebender.org/download.html) and the signed [alpha appcast](https://runebender.org/updates/alpha/appcast.xml) are live.
- Website deployment: `d3b3507e82bc863160fd45c487e943b9361223e5`.

The app and DMG passed Developer ID signing, Apple notarization, stapling and Gatekeeper assessment.
Mount/copy/eject, isolated headless startup and bundled-font captures passed; the maintainer confirmed normal Finder launch from Applications.
The public download's checksum matches the tested artifact.
[Required CI](https://github.com/fontgarden/runebender/actions/runs/40624925341) passed for the exact release commit on Linux and macOS, including formatting and security checks.
The local native suite passed 1,401 tests with 10 ignored; ignored tests are not runtime coverage.
Native proof captures, actual Pi 1.4.0 MCP image transport, and local Chat image transport through an HTTP fixture were checked without modifying the font.
That fixture does not establish compatibility with every local vision model.

The declared minimum is macOS 12.0 because of Sparkle; the actual installation test used Apple Silicon with macOS 26.6.2.
Older macOS versions, Intel installation and Linux desktop use have not been validated.
The maintainer explicitly authorized this first alpha with the remaining manual editing and two-version updater checks deferred.
This exception is recorded in the public release notes and does not mark those checks passed or waive them for future releases.

Signing remains on the maintainer's Mac.
The notarization credential profile is `runebender-notary`; Sparkle's signing key uses Keychain account `org.runebender.Runebender`.
Keep both signing private keys securely backed up outside Git; this record does not confirm that backup has been completed.
Earlier unsigned development DMGs need a manual replacement to acquire the updater.

## Shipped alpha.2

[GitHub prerelease](https://github.com/fontgarden/runebender/releases/tag/v0.1.0-alpha.2) from `79341da28d37d40feccd5f8c7c90cc8bb36ea733`, build 2, website commit `fd6fa93`.
The SHA-256 of `Runebender-0.1.0-alpha.2.dmg` is `305812b746334f65013873f95d393aa7da89b5bbf17afe2a71402d367b56bd81`.
All six [release checks](https://github.com/fontgarden/runebender/actions/runs/49386733508) passed.
The separate Windows diagnostic failed during its native smoke step.
On Apple Silicon with macOS 26.6.2, the maintainer verified manual installation, launch and saving and reopening on the final DMG.
Earlier candidate checks covered editing, undo and redo, Designspace switching, offline editing and the update menu.
The final build corrected legacy family names in static and variable exports and passed both fixture exports.
The previous app’s public key verified the final archive signature.
The interactive Sparkle upgrade was deferred for this alpha.

## Follow-up checks

- [ ] Test a real signed alpha.1-to-alpha.2 update, including clean restart, unsaved-work save/discard/cancel, cancellation, and rejected signatures.
  Use an isolated test feed and test installation and keep published archives immutable.
- [ ] Complete browser-download quarantine and offline first-launch checks on a separate Mac or clean user account.
- [ ] Test the oldest claimed macOS version or narrow the documented support claim.
- [ ] Validate the tagged Cargo install outside the checkout and perform Linux desktop smoke testing before claiming supported installation there.
- [ ] Confirm secure backups of the Developer ID private key and Sparkle archive-signing private key.
- [ ] Triage reported defects and record completed user-visible fixes under [Unreleased](CHANGELOG.md#unreleased).
- [ ] Prepare the next version's notes, bump Cargo version/lockfile and bundle build number together, then freeze and validate its own source commit.

Intel/Windows installers, crates.io, Homebrew and browser-editor catch-up remain separate follow-up work.
They are not prerequisites for a scoped Apple Silicon bug-fix alpha.

### Changelog practice

Keep `docs/CHANGELOG.md` current in the same commit as each user-visible change.
Use Added, Changed, Fixed, and Removed headings when they have entries; describe the user's observable result rather than a raw commit list.
Unreleased contains completed changes since the latest published version.
Keep outstanding tests and plans in this runbook.
At release preparation, turn Unreleased into the dated version section and start a fresh Unreleased section.
Curate `docs/releases/<version>.md` from that section, including installation requirements and actual validation limits.
The release script reads that versioned file for GitHub and Sparkle notes; review it rather than assuming changelog text is copied automatically.

## Current alpha workflow

The commands below apply to a new candidate, not to republishing alpha.1.
Increase the bundle build number for every published build, including alphas.

### Commands

Run these from the root of a clean checkout at the chosen release commit.
`build_dmg.sh` remains a local test wrapper and permits a dirty development tree.
Public packages require a clean committed checkout; preserve other work by using an isolated clone or worktree.

```sh
# Local candidate, with the icon and updater included.
./scripts/release/build_dmg.sh

# Public candidate, after installing the certificate and storing the notary profile.
python3 scripts/release/package_macos.py \
  --identity 'Developer ID Application: YOUR LEGAL NAME (TEAMID)' \
  --notary-profile runebender-notary

# OUT is the completed timestamped package directory printed above.
python3 scripts/release/release.py prepare OUT
python3 scripts/release/release.py draft OUT --installation-tested

# Publish only after reviewing the draft and testing that exact signed artifact.
python3 scripts/release/release.py publish OUT --website ../runebender-dot-org
```

`prepare` uses Sparkle's official `generate_appcast` tool and the Keychain key to sign the final DMG's update metadata.
It retains the existing archive bytes, embeds the curated notes from `docs/releases/<version>.md`, and creates `release.json` and `appcast.xml`.
For isolated testing, `prepare OUT --local-test` accepts an ad-hoc candidate and marks its metadata unavailable for publication.
That test metadata is refused by `draft` and `publish`.
`draft` requires a clean, notarized receipt, installation-test confirmation, and passing supported-platform CI for that exact commit.
It stages the already tested DMG, checksums, manifest, feed, and notes as a GitHub prerelease draft.
`publish` rechecks CI and the uploaded DMG bytes, publishes the prerelease, verifies the public download, then updates website source metadata.
It does not deploy the website: build and review that source change, commit only its explicit release paths, and push it through the website's normal deployment.
A GitHub alpha prerelease is selected explicitly by the website manifest; do not use GitHub's stable-only `/releases/latest` endpoint for this channel.

Before signing, follow [Apple's certificate setup](https://developer.apple.com/help/account/certificates/create-developer-id-certificates/) and configure notarization using the commands below.
Entering passwords and completing credential setup belongs in Apple or Terminal, never in chat or repository files.

## Release strategy

- Publish an Apple Silicon DMG after the signed artifact passes installation tests.
- Test Intel on Intel hardware and Linux on a desktop before advertising either as supported.
- Keep Windows diagnostics visible and limit distribution claims to tested platforms.
- Sign on the maintainer’s Mac and keep release credentials out of pull requests.
- Track the remaining checks in the [next-alpha checklist](#next-alpha-010-alpha2).

### Where a release comes from

- Commit the version, icon, lockfile, packaging configuration, and notes before selecting a full SHA reachable from `main`.
- Run required CI on that SHA and build in a separate clean checkout with its default target directory.
- Retain the build receipt, fixture revision, artifact hashes, and [installation test results](TESTING-MACOS.md).
- Reuse the tested files for staging and publication.
- Keep published tags and artifacts immutable and issue a new version for corrections.

### Release configuration and dependencies

The Cargo package version is the release's user-facing SemVer and tag source.
`release.toml` contains the increasing numeric macOS build number and the pinned Sparkle version, official archive SHA-256, minimum OS requirement, feed URL, public key, and Keychain account name.
The package script separates numeric Apple bundle version fields from the full alpha version and records both in its receipt.
For the next release, update the Cargo versions and lockfiles, increase `build_number` above the last published build, and add that version's curated notes before freezing its source commit.
Never reuse a published build number or rotate the public verification key casually; use Sparkle's documented key-rotation process.

The optional `macos-updater` feature uses the reviewed `sparkle-updater = 0.1.0` safe main-thread API.
It does not add unsafe code to this workspace, and its new package sources and build script were inspected before adoption.
It is MIT-licensed and links the native framework without downloading it from a Cargo build.
The separately pinned official Sparkle 2.10.1 archive is checked against its SHA-256 and its framework's signature before use.
`scripts/release/sparkle.py` fetches it explicitly into the ignored vendor cache and signs nested framework executables, helpers, and bundles from the inside out.
The application includes the framework's license notice.
Dependency review and the advisory check are not claims of a complete third-party code or license audit.

Normal `cargo run` and Linux builds omit the native updater.
The DMG script enables it by default, installs Sparkle under `Contents/Frameworks`, and links only through the app-relative framework path.
Use `--without-updates` for a signed managed distribution that omits Sparkle.
For a bundle that includes Sparkle, set `RUNEBENDER_DISABLE_UPDATES=1` or the Boolean preference `RunebenderDisableUpdates` in the `org.runebender.Runebender` domain to disable updater initialization at launch.

### Hosting and website downloads

- Host versioned artifacts and checksums on [GitHub Releases](https://github.com/fontgarden/runebender/releases).
- Review the `release.json` and `SHA256SUMS` produced by `scripts/release/release.py prepare` for the tested artifact.
- After publication, review the download metadata and signed appcast in the website checkout.
- Build and deploy the website through its normal process and verify the public download against the tested checksum.
- Report browser build and validation results separately when distributing the web editor.

### Linux and crates.io

To test the published alpha.1 from source, use the compiler pinned at that tag.

```sh
rustup toolchain install 1.96
cargo +1.96 install --locked --git https://github.com/fontgarden/runebender \
  --tag v0.1.0-alpha.1 --bin runebender runebender
```

For an untagged candidate, use `--rev FULL_RELEASE_SHA` in a clean installation test.
Use the Rust version pinned at the tag or revision you are installing.
Cargo can install from Git even while the package has `publish = false`.
Publish distro-specific system-library prerequisites rather than implying that Cargo supplies graphics, window-system, or dialog dependencies.
Use `.github/workflows/ci.yml` as the current Ubuntu dependency inventory, add compiler/linker and `pkg-config` prerequisites, and verify the resulting instructions on a clean Linux environment.

Test outside the developer checkout with a separate installation root, then remove access to the source/build directory before launching the installed executable.
In particular, `sample_shapes_ufo()` currently falls back to `CARGO_MANIFEST_DIR` for `Shapes.ufo`, while Cargo installs only the executable.
Decide how the sample asset is installed or embedded, or clearly limit that optional feature; do not claim parity with the macOS bundle until this is resolved.
Test the advertised editing workflow on a Linux desktop; headless CI does not establish native dialog, input, or GPU behavior.

`cargo install runebender --locked` from crates.io is a separate milestone.
The current manifests explicitly disable publishing, use the path-only `nufo` package, and depend on Git versions of Xilem/Masonry, NeuralType, img2bez, and spline.
[Cargo's registry dependency rules](https://doc.rust-lang.org/cargo/reference/specifying-dependencies.html#multiple-locations) require publishable registry dependencies rather than Git/path-only normal dependencies.
Adding an unrelated registry version as a fallback does not establish that it preserves the fork's behavior, including the current Metal workaround.

The public crates.io API returned no packages for `runebender`, `nufo`, or `img2bez` on October 17, 2026.
That is a point-in-time availability check, not a reservation; check names and ownership again before publication.
Inventory transitive dependencies, arrange upstream releases or deliberately maintained publishable packages, publish local dependencies in dependency order, and replace Git/path-only dependencies with compatible registry versions.
Review packaged files and licenses, retain the lockfile, and pass `cargo publish --dry-run --locked` plus a clean package-install test before enabling publication.
After publication, verify the documented registry install independently.
Retain Eli's individual crates.io ownership and add an appropriate Font Garden GitHub team owner if desired; moving a GitHub repository does not establish crates.io ownership.

### Native updates

The updater checks for newer alpha builds after the native event loop starts, and Sparkle handles the download, archive signature verification, installation UI, and relaunch.
The Runebender menu contains “Check for Updates…” and About displays the full alpha version.
Automatic checks do not imply unattended installation: the bundle disables automatic downloading and automatic installation, and Sparkle asks before installing.
When an installation requests a restart, Runebender routes it through the existing dirty-document save/discard/cancel handling.
Cancel retains the document and postpones the update; the menu command can resume the pending restart after the user is ready.
The ordinary Quit flow retains its own unsaved-document protection.

The alpha appcast is `https://runebender.org/updates/alpha/appcast.xml`.
The feed contains only archive signatures for validated public downloads, never private signing material.
The feed uses a dedicated alpha URL without an extra Sparkle channel filter.
Keep preferences outside the signed application and test both clean and dirty-document update scenarios, cancellation, offline checks, and rejected signatures between two real app builds.
The implementation has not completed those signed runtime tests merely by compiling successfully.

### Homebrew later

Start with a first-party `fontgarden/homebrew-tap` cask that installs the already notarized DMG, rather than rebuilding the GUI application from source.
The intended command would be `brew install --cask fontgarden/tap/runebender` after the tap exists.
Pin its version, architecture-specific URL, minimum macOS requirement, and SHA-256 according to the [Cask Cookbook](https://docs.brew.sh/Cask-Cookbook).
Test installation, upgrade, and uninstall before advertising it; updates for those installations should go through Homebrew.
Submission to Homebrew's main cask repository can come later.

## Local macOS package

Run on macOS with Rust from `rust-toolchain.toml`, Python 3.12 or later, and Apple's command-line tools installed:

```sh
./scripts/release/build_dmg.sh
```

This runs `cargo build --release --locked --bin runebender --features macos-updater` before packaging.
It gets the version and output directory from Cargo and the minimum macOS version from the built executable.
The default package targets the current Mac's architecture.
The command sets `CARGO_BUILD_JOBS=2` automatically below 24 GiB of memory.
On laptops, set this explicitly and serialize builds and browser checks as described in [Build resources](../AGENTS.md#build-resources).

Each build goes into a fresh timestamped directory under `target/macos/` on an Apple Silicon host with Cargo's default target directory.
The directory contains the `.dmg`, `SHA256SUMS`, `build-info.json`, and `volume/Runebender.app`.
Existing output directories are never overwritten; pass `--output /path/to/a/new-directory` for another build.
The app includes Runebender's license files and the license for its embedded Virtua Grotesk font.
Core editing does not require a source checkout or a Rust installation on the recipient's Mac.
Local AI models, training tools, and their runtimes are separate installations.

`--unsigned` uses ad-hoc signing for local testing.
It does not provide a Developer ID identity, notarization, or a public distribution build accepted by Gatekeeper.
Do not publish it as the normal macOS download.

To package another architecture, first install its Rust target and pass it explicitly:

```sh
rustup target add x86_64-apple-darwin
python3 scripts/release/package_macos.py --unsigned --target x86_64-apple-darwin
```

The supported target names are `aarch64-apple-darwin` and `x86_64-apple-darwin`.
Each target produces a separate DMG.
Keep the matching `runebender-<target>-symbols.zip` beside its build receipt for crash symbolication.
The packager records the symbol archive name and SHA-256 in the receipt.
Only the Apple Silicon DMG shipped with alpha.1.
Cross-compilation and a minimum OS declaration do not replace testing on that hardware and OS.
Packaging rejects dynamic dependencies outside Apple's system library directories instead of producing an app that depends on a developer's Homebrew installation.

## Apple enrollment and signing setup

Public direct downloads use a **Developer ID Application** certificate and Apple's notarization service.
Set up signing on the release Mac using the maintainer’s [Apple Developer account](https://developer.apple.com/programs/enroll/).

Follow Apple's [Developer ID guide](https://developer.apple.com/developer-id/) to create a Developer ID Application certificate and install it with its private key in the signing Mac's Keychain.
List available signing identities:

```sh
security find-identity -v -p codesigning
```

Store notarization credentials in the Keychain using the interactive command:

```sh
xcrun notarytool store-credentials runebender-notary
```

Use an authentication method supported by `notarytool`, such as an Apple Account with an app-specific password and the membership's Team ID.
Keep passwords, private keys, exported certificates, and API keys out of the repository and chat.
The packaging command accepts a Keychain profile name rather than credentials.

## Signed public package

```sh
python3 scripts/release/package_macos.py \
  --identity 'Developer ID Application: YOUR LEGAL NAME (TEAMID)' \
  --notary-profile runebender-notary
```

The command signs the application with the hardened runtime and a secure timestamp, submits an archive to Apple, waits for acceptance, and staples and validates the app's ticket.
It then creates and signs the DMG, submits that DMG, staples its ticket, and assesses both the app and image with Gatekeeper.
Checksums are written only after those checks succeed.
Notarization response JSON is kept alongside the artifact; rejected submissions also request Apple's diagnostic log.
A failed build may leave partial output for diagnosis; choose a new output directory after correcting the error.
No runtime exceptions or App Sandbox entitlements are added by default.
Test the actual signed application, including file dialogs, clipboard, rendering, saving, and any external tools intended for the release.

The default application icon comes from `assets/icons/runebender.png` and is temporary artwork for testing.
Pass `--icon /path/to/Runebender.icns` or `--icon /path/to/Runebender.png` to override it.
Square PNGs must be at least 1024 pixels wide; the package script converts them with Apple's icon tools before signing.
The bundle identifier is `org.runebender.Runebender`; keep it stable across releases.
The application is opened from Applications and fonts are opened through File > Open or a drop onto the editor window.
Finder document associations are not advertised until native open-document event handling has been implemented and tested.

Apple's [packaging guidance](https://developer.apple.com/documentation/xcode/packaging-mac-software-for-distribution) recommends notarizing the outermost distribution container.
The current script also notarizes the standalone app first, so both its staged app and its DMG have stapled tickets; that adds an extra submission.
The package script uses `syspolicy_check distribution` where available, falling back to `spctl` on older macOS hosts, following [Apple DTS testing guidance](https://developer.apple.com/forums/thread/130560).

## v0.1 release gates

- Choose the supported Mac architectures and test the oldest supported macOS version on each.
- Supply and review the application icon and Finder presentation of the DMG.
- Complete Apple enrollment, install the signing identity, and validate the signed and notarized artifacts.
- Download the final DMG through a browser on a separate Mac or clean user account, retaining quarantine metadata.
  Verify mounting, copying to Applications, ejecting, and launching without a terminal or developer tools.
  Repeat first launch without network access to check stapled tickets.
- Exercise a representative UFO and Designspace: open, edit, undo, save, close, reopen, and compile.
  Use disposable copies and verify that unrelated source data survives the round trip.
- Verify first launch with no source checkout, no local AI runtime, and no developer-specific environment variables.
- Decide whether Finder's Open With and dropping a font onto the app icon are required for v0.1.
  These need native macOS open-document event handling and bundle document declarations.
- Pass the repository's required native CI checks on supported platforms.
  Document unsupported-platform failures honestly without turning off their diagnostic coverage.
- Review third-party license and notice requirements for the binary's complete dependency graph.
  The packaged project and font licenses are a starting point, not a complete dependency-license audit.
- Write release notes covering supported source formats, known limitations, backup advice, and separately installed AI features.
- Publish the validated DMGs and checksums on a tagged GitHub Release, then update the website's installation instructions to link to those artifacts.

Review these gates before creating each new release tag; record any maintainer-approved deferrals explicitly.
Signing and notarization have not been validated merely by successfully creating a local test DMG.

## CI archives and provenance

The [release archive workflow](../.github/workflows/release.yml) creates a tracked-source tarball and an x86-64 Linux tarball using the pinned Rust toolchain and the committed Cargo lockfiles.
An ordinary manual run prepares review artifacts.
A run on a tag matching the package version also creates GitHub SLSA build provenance for both archives and their SBOM documents.
The macOS procedure above handles signing, notarization, and the public GitHub Release.

The artifact includes checksums and separate SPDX and CycloneDX inventories for the native Cargo lockfile and the browser Cargo and npm lockfiles.
The inventories describe the lockfile inputs, including applicable build and platform variants.
The Linux package includes the bundled font and Fontspector redistribution notices.
It includes the Shapes sample at `static-fonts/Shapes.ufo`, which can be selected with `RUNEBENDER_SAMPLE_SHAPES`.
Archive assembly fixes source dates, ownership, modes and member ordering.
A repeat build can also depend on the hosted runner image and system library versions.

After downloading the workflow artifact, check the checksums and verify the attestation for the particular tarball.

```sh
sha256sum --check SHA256SUMS
gh attestation verify --repo fontgarden/runebender runebender-VERSION-linux-x86_64.tar.gz
```
