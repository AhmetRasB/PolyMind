# Releasing Polymind

Releases are built by GitHub Actions (`.github/workflows/release.yml`) when a tag `vX.Y.Z` is pushed.

1. Bump the version in `Cargo.toml` (`[workspace.package]`) and `apps/desktop/src-tauri/tauri.conf.json` (they must equal the tag).
2. `git tag vX.Y.Z && git push origin vX.Y.Z`. Use `vX.Y.Z-beta.N` for pre-releases (these are not offered to the in-app updater).
3. The workflow builds installers for macOS (Apple silicon and Intel), Windows and Linux and publishes a GitHub Release with `latest.json`.

## Updater key

In-app updates are verified with an ed25519 key pair made by `pnpm tauri signer generate`. The public key lives in
`tauri.conf.json`. The private key is never committed: it is stored as the repository secret `TAURI_SIGNING_PRIVATE_KEY`
(and kept offline by the maintainer). Losing it means installed apps can no longer verify updates and users must reinstall.

## Code signing

The installers are not yet signed with an Apple Developer ID or a Windows certificate, so macOS and Windows show a warning on
first launch. This is separate from the updater key above.
