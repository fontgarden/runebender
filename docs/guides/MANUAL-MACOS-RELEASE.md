# Make a macOS DMG and publish a release manually

This guide is for a maintainer releasing Runebender from Terminal on a Mac, without an AI assistant.
The checked-in Python scripts perform the repeatable build and signing operations; you choose the source commit, test the app, review the draft, and publish it.
It covers the current Apple Silicon alpha channel.
For release history and outstanding validation, see [the release runbook](../RELEASING.md); use [the macOS testing checklist](../TESTING-MACOS.md) for each candidate.

## What is public, and what stays private?

This guide can live in the public repository.
It does not need your Apple login email, password, or private keys.
A practical professional setup is a public, versioned release procedure plus credentials stored separately in a password manager, Keychain, or a restricted CI secret store.
For this project, signing locally with Keychain is sufficient.

| Item | Where it belongs |
| --- | --- |
| Build commands, versions, checksums, bundle ID, feed URL | Public repository |
| Sparkle **public** verification key | Public `release.toml` and the app |
| Apple Team ID and signing certificate name | Not secrets; use placeholders in reusable instructions |
| Developer ID certificate (`.cer`) | Public certificate material; it cannot sign without its private key |
| Developer ID **private key**, including a `.p12` export | Login Keychain; encrypted backup outside Git |
| Sparkle **private** update-signing key | Login Keychain; encrypted backup outside Git |
| Apple app-specific password or API private key (`.p8`) | Keychain or a restricted secret store |
| Apple/GitHub account passwords, tokens, SSH private keys, recovery codes | Password manager/Keychain and secure recovery storage |
| Build logs, receipts and debug symbols | Maintainer archive; inspect for local paths and account details before sharing |

A Keychain profile name such as `runebender-notary` is only a label, not a password.
The Sparkle Keychain account `org.runebender.Runebender` is also a label.
Signed software exposes certificate identity information, including the developer name and Team ID; signing does not provide anonymity.
Do not treat the certificate as a place for confidential information.
The Apple account login email need not appear in this guide or the release notes.

Never commit credentials, even to a private repository or an ignored file that might later be staged.
Base64 encoding a key does not encrypt it.
If a secret is accidentally committed, revoke or rotate it; deleting the latest copy does not remove it from history.

## 1. Set up the release Mac once

You need:

- An active Apple Developer Program membership and permission to create Developer ID certificates.
- Apple's command-line tools, including `codesign`, `notarytool`, `stapler`, `hdiutil`, and `dsymutil`.
- Rust installed through rustup; the checkout's `rust-toolchain.toml` selects the required compiler.
- Python 3.12 or newer, Git, and GitHub CLI (`gh`).
- GitHub access to `fontgarden/runebender` and the website repository.
- Node and the pnpm version declared in the website's `package.json` for website deployment.

Install Apple's tools if they are missing:

```sh
xcode-select --install
```

Check the tools:

```sh
xcode-select -p
xcrun --find notarytool
xcrun --find dsymutil
python3 --version
rustup --version
gh --version
```

Authenticate GitHub CLI interactively if necessary:

```sh
gh auth login
gh auth status
```

Git-over-SSH access and GitHub CLI API authentication are separate.
Being able to push with SSH does not by itself authenticate `gh release`.
Do not put a GitHub token into a command in this guide.

### Apple application-signing certificate

If `security find-identity -v -p codesigning` already lists a valid **Developer ID Application** identity, you normally do not need another certificate.
For a new signing Mac:

1. Open **Keychain Access** and choose **Certificate Assistant → Request a Certificate From a Certificate Authority…**.
2. Enter your email and name, leave the CA email blank, and choose **Saved to disk**.
3. In [Apple Developer Certificates](https://developer.apple.com/account/resources/certificates/list), create a **Developer ID Application** certificate, select the current G2 option if offered, and upload the saved certificate signing request.
4. Download the `.cer` file and open it to import it into the **login** keychain on the Mac that created the request.
5. In Keychain Access → My Certificates, expand the certificate and confirm that its private key appears underneath it.

A Developer ID Installer certificate is for installer packages; this app-and-DMG workflow uses Developer ID Application.
A `.cer` downloaded onto another Mac is not enough: that Mac also needs the matching private key.
Follow [Apple's Developer ID instructions](https://developer.apple.com/help/account/certificates/create-developer-id-certificates/) if the portal changes.

List usable signing identities:

```sh
security find-identity -v -p codesigning
```

Later, use the full name shown, for example `Developer ID Application: YOUR LEGAL NAME (TEAMID)`.

### Notarization credentials

Create an app-specific password at [Apple Account](https://account.apple.com/) under **Sign-In and Security → App-Specific Passwords**.
Give it a recognizable label such as “Runebender notarization”.
Then run:

```sh
xcrun notarytool store-credentials runebender-notary
```

Follow the interactive prompts for Apple Account authentication, your Team ID, and the app-specific password.
Enter the password at the secure prompt, not as a command-line argument.
Wait for successful validation and “Credentials saved to Keychain”.
You can check access later without revealing the password:

```sh
xcrun notarytool history --keychain-profile runebender-notary
```

Changing your main Apple Account password revokes app-specific passwords; generate a replacement and rerun `store-credentials` if necessary.
See [Apple's app-specific password guidance](https://support.apple.com/en-us/102654).

### Sparkle update-signing key

Sparkle uses a separate private key to authenticate update archives.
Keep using the existing Runebender key whose public half is committed in `release.toml`.
Do not generate a replacement just to make an error disappear: existing installations trust the existing public key.

From the Runebender checkout, fetch and verify the pinned Sparkle tools:

```sh
python3 scripts/release/sparkle.py
```

The final output line is the tool directory, normally `target/vendor/Sparkle-VERSION/distribution`.
Use that actual directory as `SPARKLE_DIR`:

```sh
SPARKLE_DIR='/absolute/path/printed/by/the/command'
"$SPARKLE_DIR/bin/generate_keys" --help
"$SPARKLE_DIR/bin/generate_keys" --account org.runebender.Runebender -p
```

The printed public key must equal `[sparkle].public_key` in `release.toml`.
If the key is missing, restore the existing key from your encrypted backup using the pinned tool's import option and the same account name.
Do not proceed with a mismatched key.
The release preparation command checks this match too.

### Back up keys before relying on this Mac

In Keychain Access, export the Developer ID certificate **with its private key** as a password-protected `.p12` file.
Keep it in encrypted storage outside every repository and keep its password in your password manager.
A certificate-only export cannot restore signing ability.

Use Sparkle's `generate_keys --help` for the pinned version's private-key export/import options (`-x` and `-f` in the documented tool), preserving the configured account name.
Treat an exported Sparkle key as plaintext secret material unless you have explicitly encrypted its storage.
Do not export it into the checkout, a public folder, or a shared terminal transcript.
Verify recovery on a controlled machine before retiring the original Mac.
See [Sparkle's key storage and rotation documentation](https://sparkle-project.org/documentation/#3-segue-for-security-concerns).

Keep a private password-manager note identifying the signing account, Team ID, backup locations, backup passwords, and account-recovery method.
The public guide should describe those locations generically rather than contain the credentials themselves.

## 2. Prepare a release commit

Before every release, check both Apple services from the signing Mac.

```sh
security find-identity -v -p codesigning
xcrun notarytool history --keychain-profile runebender-notary
```

A valid signing certificate can coexist with a blocked notarization account.
If Apple returns HTTP 403 about a missing or expired agreement, the Account Holder should review the pending terms at [Apple Developer](https://developer.apple.com/account/).
Apple may still return 403 briefly after acceptance.
Wait a few minutes and repeat the history check before submitting a build.
Replacing the signing key will not resolve an agreement error.


Work in the canonical `fontgarden/runebender` repository.
Use a clean release-preparation branch or checkout; preserve any ongoing editor work elsewhere.
The following version is an example, not a claim that it is still the next unused version:

```sh
VERSION='0.1.0-alpha.2'
TAG="v$VERSION"
gh release list --repo fontgarden/runebender
```

Before choosing it, inspect existing releases, tags, and the public appcast.
Choose a new version and a numeric build number greater than every published build.
An unpublished GitHub draft can reserve a release name too.

Prepare these files together:

1. Update the package version together in `Cargo.toml`, `crates/runebender_core/Cargo.toml`, and `crates/runebender_editor/Cargo.toml`.
2. Refresh the matching local package versions in `Cargo.lock`, `fuzz/Cargo.lock`, `web/Cargo.lock`, and `web/qa-worker/Cargo.lock`.
   For a version-only bump, edit just the version lines under the matching Runebender package names and review the diff.
   A root Cargo check alone misses the separate workspaces.
3. Increase `[macos].build_number` in `release.toml`.
4. Move completed user-visible changes from `docs/CHANGELOG.md` → Unreleased into a dated version section and create a fresh Unreleased section.
5. Write `docs/releases/VERSION.md` with changes, supported hardware/OS, installation instructions, known limitations, and actual test results.

Keep the bundle ID, Sparkle public key, and alpha feed URL stable.
The scripts currently publish **alpha prereleases**, including the alpha update feed and `--latest=false` behavior.
A stable release needs a deliberate channel/tooling change first.

Review and commit only the intended files:

```sh
git diff --check
git diff -- Cargo.toml crates/runebender_core/Cargo.toml crates/runebender_editor/Cargo.toml Cargo.lock fuzz/Cargo.lock web/Cargo.lock web/qa-worker/Cargo.lock release.toml docs/CHANGELOG.md "docs/releases/$VERSION.md"
git add Cargo.toml crates/runebender_core/Cargo.toml crates/runebender_editor/Cargo.toml Cargo.lock fuzz/Cargo.lock web/Cargo.lock web/qa-worker/Cargo.lock release.toml docs/CHANGELOG.md "docs/releases/$VERSION.md"
git commit -m "Prepare Runebender $VERSION"
```

Merge through the project's normal review process and push the chosen commit to `main` so CI runs.
Use [the contributor checks](../CONTRIBUTING.md#choose-checks-for-the-change) and [CI](../../.github/workflows/ci.yml) as the current validation requirements.
Do not label tests passed when they were skipped.

## 3. Freeze the source and use a clean checkout

Use the full commit SHA you intend to release, not a moving branch name:

```sh
RELEASE_SHA='REPLACE_WITH_FULL_COMMIT_SHA'
RELEASE_ROOT="$HOME/Runebender-releases/$VERSION"
mkdir -p "$RELEASE_ROOT"
git clone git@github.com:fontgarden/runebender.git "$RELEASE_ROOT/source"
cd "$RELEASE_ROOT/source"
git checkout --detach "$RELEASE_SHA"
git status --short
git rev-parse HEAD
```

Stop if the checkout is dirty or HEAD differs from your chosen SHA.
Use a new release directory if one already exists; do not overwrite a previous candidate.
These shell variables persist only in the current Terminal session; set them again when opening another terminal.

Start full CI as soon as the release commit lands on main so it runs during packaging.
Routine push checks alone cannot authorize publication.
Verify the run targets the exact release SHA and wait for all six required jobs before drafting.

```sh
gh workflow run ci.yml --repo fontgarden/runebender --ref main
gh run list --repo fontgarden/runebender --workflow ci.yml --event workflow_dispatch --commit "$RELEASE_SHA"
```

Open the matching run with `gh run view RUN_ID --repo fontgarden/runebender --web` and wait for success.
The current release gate requires all six named jobs: repository hygiene, minimum Rust on Linux and macOS, current-stable Linux compatibility, browser editor, and security advisories.
Local browser development can be deferred, but the publication script still requires its CI job.
If CI names change, update and test the release gate as part of a reviewed source change rather than bypassing it.

## 4. Build, sign, and notarize the DMG

For a disposable development DMG only, `./scripts/release/build_dmg.sh` makes an ad-hoc signed local build.
It is not a public release candidate.
For a public build, stay in the clean release checkout and run:

```sh
SIGNING_IDENTITY='Developer ID Application: YOUR LEGAL NAME (TEAMID)'
OUT="$RELEASE_ROOT/artifacts"
CARGO_BUILD_JOBS=2 python3 scripts/release/package_macos.py \
  --identity "$SIGNING_IDENTITY" \
  --notary-profile runebender-notary \
  --target aarch64-apple-darwin \
  --output "$OUT"
```

Replace the identity with the exact name from `security find-identity`.
`OUT` must not exist yet; its parent directory may exist.
Keep the Mac awake and connected during building and notarization, and run one heavy build at a time on a laptop.

The script:

1. Builds the locked release binary with the pinned toolchain and macOS updater.
2. Preserves debug symbols, strips the distributed executable, and assembles the icon, resources, licenses, and Sparkle framework.
3. Signs nested helpers and the app with Developer ID, hardened runtime, and a secure timestamp.
4. Submits the app to Apple, waits for acceptance, and staples its ticket.
5. Creates and signs the DMG, notarizes and staples it, and assesses the app and DMG for distribution.
6. Writes the final checksum and build receipt.

Apple notarization is a separate automated service from App Store review; a successful compile does not mean notarization succeeded.
Wait for the packaging command to finish successfully.
If Keychain asks for access, enter your **login Keychain password**, normally your Mac login password.
“Allow” grants the request; “Always Allow” remembers access for that requesting tool and key.

Inspect the outputs:

```sh
cat "$OUT/build-info.json"
cat "$OUT/app-notarization.json"
cat "$OUT/dmg-notarization.json"
(cd "$OUT" && shasum -a 256 -c SHA256SUMS)
```

Both notarization results must say `Accepted`; the receipt must name the expected commit, version, build number, target, and `signing: notarized` with `source_dirty: false`.
Use `Runebender-<version>.dmg` for the public download, for example `Runebender-0.1.0-alpha.2.dmg`.
Keep the platform, architecture and notarization status in release metadata.
Check the same filename in `build-info.json`, `SHA256SUMS`, the Sparkle enclosure, GitHub assets and website links.
Never rename a published file or reuse a local test image for distribution.
For subsequent commands:

```sh
DMG="$OUT/Runebender-$VERSION.dmg"
xcrun stapler validate "$DMG"
codesign --verify --deep --strict "$OUT/volume/Runebender.app"
```

Do not edit, strip, or replace anything inside the signed app afterward.
Do not rebuild between testing and uploading: release these exact bytes.
Keep the `runebender-<target>-symbols.zip` archive outside the DMG for crash investigation.

## 5. Test the exact candidate

Follow [TESTING-MACOS.md](../TESTING-MACOS.md), recording passed, failed, or not run for each check and the exact DMG SHA-256.
At minimum, the hands-on installation flow is:

1. Save your font work and quit Runebender.
2. Back up the previous application outside Applications if needed, then open the new DMG.
3. Drag Runebender into Applications and replace the previous copy when prompted.
4. Eject the DMG and launch the copy in Applications, not the mounted disk image.
5. Verify the version, empty initial glyph grid, File → Open, editing, undo/redo, saving and reopening disposable UFO/Designspace sources.
6. Check the menu updater and offline behavior.
   Complete the two-version test after generating the archive signature in step 6 and before drafting.

Also test browser-download quarantine and offline first launch on a clean account or another Mac.
Do not remove quarantine attributes to obtain a passing result.
Do not use production fonts for destructive test cases.
The old first-alpha test exception does not automatically apply to a new release.

Before publication, an update check against the public feed will not offer your unpublished candidate.
Use an isolated test feed for a real older-to-newer update test; do not point existing users at a test build.
Record unresolved checks honestly and resolve release blockers before proceeding.

## 6. Prepare signed update metadata

From the same clean release checkout:

```sh
python3 scripts/release/release.py prepare "$OUT"
```

This reads the versioned notes, checks the existing Sparkle Keychain key against the app's public key, and signs the final DMG for Sparkle.
It produces `release-notes.md`, `release.json`, and `appcast.xml` without changing the DMG.
The appcast contains the archive's public signature; it does not contain the private key.

Review those files and check the checksum again:

```sh
cat "$OUT/release-notes.md"
cat "$OUT/release.json"
cat "$OUT/appcast.xml"
(cd "$OUT" && shasum -a 256 -c SHA256SUMS)
```

Check the download URL, tag, version, increasing build number, minimum OS, and architecture.
Do not use `--local-test` for publication; it deliberately produces non-publishable metadata.

## 7. Create and review the GitHub draft

Only after completing the installation checklist:

```sh
python3 scripts/release/release.py draft "$OUT" --installation-tested
gh release view "$TAG" --repo fontgarden/runebender --web
```

`--installation-tested` is your assertion that the checklist was completed, not a switch that runs tests.
The script verifies the artifact and exact-commit CI, then creates a draft prerelease targeted at that commit.
It refuses an existing tag pointing somewhere else and does not overwrite an existing release.
There is no need to create a tag manually first: the GitHub release creation command targets the recorded commit.

The draft uploads only the DMG, `SHA256SUMS`, `release.json`, and `appcast.xml`, with the curated notes.
Do not upload the entire output directory, debug symbols, Keychain exports, or private credentials.
Review the draft's title, source commit, alpha version, notes, and four attachments before continuing.

## 8. Publish GitHub, then deploy the website

Prepare a clean, up-to-date checkout of `eliheuer/runebender-dot-org` before publishing.
For example, clone it once if you do not already have a suitable checkout:

```sh
git clone git@github.com:eliheuer/runebender-dot-org.git "$RELEASE_ROOT/website"
WEBSITE="$RELEASE_ROOT/website"
git -C "$WEBSITE" status --short
```

If reusing a checkout, set `WEBSITE` to its absolute path and update its `main` branch with `git pull --ff-only` only after confirming it is clean.
Review the existing `public/updates/alpha/appcast.xml`: the new build number must be higher.

**The next command makes the GitHub release public:**

```sh
python3 scripts/release/release.py publish "$OUT" --website "$WEBSITE"
```

It rechecks CI, verifies the uploaded DMG's bytes, publishes the draft, verifies the public download, and updates two files in the website checkout:

- `src/data/release.json`: current download metadata.
- `public/updates/alpha/appcast.xml`: the new update entry plus previous entries.

It does not commit, push, or deploy the website.
Do not click Publish in the GitHub browser first; this command expects a draft.

Review the testing details in `src/pages/download.astro` against this build.
The manifest does not update hand-written testing claims.
Include that page in the website commit if it changes.

Review and deploy the website:

```sh
cd "$WEBSITE"
git diff -- src/data/release.json public/updates/alpha/appcast.xml
pnpm install --frozen-lockfile
COREPACK_ENABLE_AUTO_PIN=0 pnpm build
git diff --check
git add src/data/release.json public/updates/alpha/appcast.xml
git commit -m "Publish Runebender $VERSION download and update feed"
git push origin main
```

Use the pnpm version declared in `package.json` and resolve any build failure before pushing.
If repository protection requires a pull request, merge that reviewed change instead of pushing directly to `main`.
Wait for the website's GitHub Pages deployment to succeed.
Publishing a GitHub prerelease alone does not update the website or the feed used by installed apps.

Finally:

1. Open [runebender.org](https://runebender.org/) and [Downloads](https://runebender.org/download.html).
2. Confirm the button downloads the intended version and architecture.
3. Verify the browser-downloaded file with `shasum -a 256 /path/to/downloaded.dmg` against the saved receipt.
4. Inspect [the public alpha appcast](https://runebender.org/updates/alpha/appcast.xml) for the new build and download URL.
5. Confirm an older installed alpha sees the update, and record the result.

## 9. Archive the release record

Keep the exact DMG, checksums, build receipt, notarization responses, debug-symbol archive, generated feed, notes, test results, source SHA, and CI/deployment links in a backed-up maintainer archive outside `target/`.
`cargo clean` deletes build outputs inside `target/`.
The explicit `OUT` location above avoids that problem.
Update the public runbook's shipped history and remaining tests without copying credentials or unnecessarily exposing private paths.

Published versions, tags, and downloadable files are immutable records.
Ship a new version/build for fixes instead of silently replacing an existing DMG.
A rollback through Sparkle should be a newly numbered, tested build containing the reverted code; lowering the feed's build number does not downgrade existing installations.

## Troubleshooting and interrupted releases

| Symptom | Action |
| --- | --- |
| No usable Developer ID identity | Check certificate expiry, login Keychain, and the matching private key; import the private-key backup if necessary. |
| Keychain repeatedly prompts | Confirm the login Keychain password and requesting tool; Allow is per request, while Always Allow persists that tool/key permission. |
| Notarization authentication fails | Validate `notarytool history`; replace revoked app-specific credentials through the interactive `store-credentials` command. |
| Apple returns Invalid | Read the notarization JSON/log; fix the actual signing or bundle problem and build a new candidate. |
| Output directory already exists | Preserve it and choose a new path, such as `artifacts-2`; never overwrite the candidate already tested. |
| Dirty-source refusal | Commit intended changes and choose a new SHA, or build from a clean clone; do not bypass the check. |
| Sparkle key mismatch | Restore the original private key and correct account; consult the documented key-rotation process if recovery is impossible. |
| CI gate fails despite some green checks | Confirm the exact source SHA, complete CI run, all required job names, and API access; partial or scheduled advisory-only runs are insufficient. |
| Draft already exists | Inspect it with `gh release view`; do not rerun creation or overwrite assets blindly. |
| Package submission is interrupted | Use the submission ID, if available, with `notarytool info`/`log`; an incomplete directory is not a completed candidate. |
| Publish fails partway through | First check whether GitHub is already public; do not assume the operation rolled back. |

For an Apple submission ID:

```sh
xcrun notarytool info SUBMISSION_ID --keychain-profile runebender-notary
xcrun notarytool log SUBMISSION_ID --keychain-profile runebender-notary /tmp/runebender-notary-log.json
```

After an interrupted publish:

```sh
gh release view "$TAG" --repo fontgarden/runebender \
  --json isDraft,isPrerelease,targetCommitish,assets
git -C "$WEBSITE" diff -- src/data/release.json public/updates/alpha/appcast.xml
```

If it is still a draft, resolve the error and retry only after checking the artifact and website state.
If it is already public, `publish` cannot simply be rerun because it expects a draft.
Verify the public DMG checksum against the local receipt, then finish the website metadata update: copy the verified `release.json` into `src/data/release.json` and merge the new appcast item into the existing feed while preserving older entries and rejecting duplicate or decreasing build numbers.
Review, build, commit, and deploy those two files as above.
Do not republish or replace the public DMG to recover a website failure.

## How this can evolve professionally

Keep the release scripts and this runbook under code review, use reproducible inputs where possible, and retain evidence tied to each immutable release.
Keep signing access restricted to maintainers who publish releases.
If signing later moves into CI, use protected release environments and secret storage, import keys into a temporary runner Keychain, and keep credentials unavailable to untrusted pull-request jobs.
That migration is optional; it is not necessary to release manually from this Mac.

## Primary references

- [Apple: Developer ID certificates](https://developer.apple.com/help/account/certificates/create-developer-id-certificates/)
- [Apple: Notarizing macOS software](https://developer.apple.com/documentation/security/notarizing-macos-software-before-distribution)
- [Apple: App-specific passwords](https://support.apple.com/en-us/102654)
- [Sparkle: Signing, key recovery, and testing updates](https://sparkle-project.org/documentation/)
- [GitHub CLI: Creating releases](https://cli.github.com/manual/gh_release_create)
