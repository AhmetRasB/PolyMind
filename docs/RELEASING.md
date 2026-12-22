# Releasing Polymind

Releases are built by GitHub Actions (`.github/workflows/release.yml`) when a tag `vX.Y.Z` is pushed. The workflow never
publishes anything: it fills a **draft** release, and a maintainer publishes it by hand.

1. Bump the version in `Cargo.toml` (`[workspace.package]`) and `apps/desktop/src-tauri/tauri.conf.json`. Both must equal
   the tag without the `v`. Check before tagging: `sh scripts/check-release-version.sh vX.Y.Z`. CI runs the same script on
   every push to `main` and every pull request (both files must carry the same version), and the release workflow runs it first and stops on a mismatch.
2. `git tag vX.Y.Z && git push origin vX.Y.Z`. Use `vX.Y.Z-beta.N` for pre-releases: the draft is then marked as a
   pre-release, which the in-app updater never offers.
3. The workflow creates one draft release for the tag (a re-run reuses it; a tag whose release is already published is
   refused) and builds in parallel: macOS Apple silicon (`aarch64`), macOS Intel (`x64`), Windows (x64) and Linux (x64,
   built on Ubuntu 24.04). Each build uploads its installers and signed update bundle into the draft and adds its entry
   to `latest.json`.
4. A last job checks the draft: `latest.json` must have an entry for `darwin-aarch64`, `darwin-x86_64`,
   `windows-x86_64` and `linux-x86_64`, each signed and pointing at the tag. If a build failed, re-run that job.
5. Open the draft on GitHub, replace the release text with notes for users (see "Release notes" below), and press
   **Publish release**. Only now can users and the in-app updater see it.

## Updater key

In-app updates are verified with an ed25519 key pair made by `pnpm tauri signer generate`. The public key lives in
`tauri.conf.json`. The private key is never committed: it is stored as the repository secret `TAURI_SIGNING_PRIVATE_KEY`
(and kept offline by the maintainer). Losing it means installed apps can no longer verify updates and users must reinstall.

## Code signing

The installers are not yet signed with an Apple Developer ID or a Windows certificate, so macOS and Windows show a warning on
first launch. This is separate from the updater key above. How a teammate gets past the macOS Gatekeeper warning ("Open Anyway",
or removing the quarantine flag when macOS calls the app damaged) is in the README under "Install on macOS".

## How an update reaches users

1. You push a tag `vX.Y.Z` and publish the draft (see above). The release workflow has built the installers, signed the update
   bundles with the updater key and uploaded them together with `latest.json` (version, release notes, one download URL and one
   signature per platform).
2. The endpoint in `tauri.conf.json` (`https://github.com/AhmetRasB/PolyMind/releases/latest/download/latest.json`) always points at
   the newest stable release (`vX.Y.Z-beta.N` pre-releases are never "latest", so they are not offered).
3. The desktop app looks at that file by itself: about 15 seconds after start and then every 6 hours (the user can switch this off in
   Settings > Accounts & models > Updates). A plain browser tab never checks: only the desktop app has an updater.
4. If `latest.json` names a newer version than the running app, a small popup appears in the corner: "Polymind X.Y.Z is available"
   with the first lines of the release notes and the buttons "Update now", "Later" (hidden for 24 hours, per version) and
   "Skip this version". The same state puts a dot on the avatar menu's Settings entry and shows in the Updates card.
5. "Update now" downloads the bundle (progress bar), the updater verifies the signature against the public key in `tauri.conf.json`,
   installs it, and asks to restart. If a chat run, council run, recording or automation is active, the app first says
   "Updating will stop N running tasks" with Cancel / Update anyway. Nothing is ever installed without that click.
6. After the restart the app shows "Updated to X.Y.Z" once, with the notes.

### Release notes

The update popup shows the notes from `latest.json`, which the workflow fills from `RELEASE_BODY` at the top of
`release.yml`. Today that is a fixed text about installers and signing, so every update would show the same words. Before
publishing, write real notes for users (short lines): edit `RELEASE_BODY` for the next tag, or edit the draft's text and,
if the popup should show the same notes, the `notes` field of the draft's `latest.json`.

### Testing it

* Without a release: `target/debug/examples/ui_dev <dist> --demo` has a scripted fake updater (reports 9.9.9, simulates the download;
  `PM_DEMO_UPDATE_FAIL=1` makes the first install fail so the failure text and retry can be seen).
* End to end: install a build with a lower version (for example `0.1.0`), publish a real release with a higher tag, open the installed
  app and wait 15 seconds (or press "Check now").

## What does NOT work yet: permissions are asked again after every update (macOS)

The app is not signed with an Apple Developer ID and not notarized. macOS ties privacy permissions (microphone, screen recording,
accessibility, files and folders, keychain access) to the app's *code-signing identity*. An ad-hoc or unsigned build gets a new
identity with every build, so after an update macOS treats the new app as a different program: it asks for the same permissions
again and the keychain may ask to allow access to the saved API keys again. This is not a bug in the update code; the update itself
installs correctly. It goes away once every release is signed with the same stable identity:

* Short term: sign all releases with one certificate (a Developer ID Application certificate, or at least the same self-made
  signing certificate each time) so the identity does not change between versions.
* Proper fix: Developer ID signing plus notarization (also removes the "unidentified developer" warning on first launch). The CI
  needs the certificate and the notarization credentials as repository secrets; the workflow does not set them up yet.

Windows has the same kind of gap (no code-signing certificate: SmartScreen warns on first launch) but no per-update permission prompts.
