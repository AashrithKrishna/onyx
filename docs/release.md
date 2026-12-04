# Releasing Onyx

Releases go to GitHub Releases (`AashrithKrishna/onyx`); the update feed is `appcast.xml` on the `gh-pages` branch (GitHub Pages). Everything is signed with a self-signed identity; the Apple Developer account is not used.

`cargo xtask release` is a dry run: it builds, signs, verifies, packs `dist/Onyx-<version>.dmg` and `.zip`, writes `dist/appcast.xml` and `dist/notes.md`, prints every warning and publishes nothing. `--publish` is the only way to run `gh release create` and push `gh-pages`.

## One-time setup (the owner, at the Mac)

1. Create the signing identity (asks for your login password; idempotent):
   `scripts/make-signing-identity.sh`
   It exports a `.p12` to `~/Desktop/Onyx-Signing.p12`: store it offline, then delete the Desktop copy.
2. Create the update key (stores the private key in the login Keychain; idempotent):
   `scripts/make-update-key.sh`
   It writes the public key to `crates/onyx-app-mac/resources/sparkle-public-key.txt`. Commit that file.
3. Back up the private key by hand: `scripts/make-update-key.sh --export ~/Desktop/onyx-update-key.txt`, paste the file into a Bitwarden secure note, then delete the file (`rm -P`).
4. Enable GitHub Pages: repo Settings > Pages > Deploy from branch `gh-pages` (the branch is created by the first publish).
5. Optional gate prerequisites: install full Xcode, then `cargo xtask gate --accept-baseline`.

## Releasing

1. Set `[workspace.package].version` in `Cargo.toml` (x.y.z; the build number is `major*1000000 + minor*1000 + patch` and must grow).
2. Commit, then tag the commit: `git tag v<version>`.
3. `cargo xtask gate` (the 5b hitch test and bench regression; a stale or skipped record blocks `--publish`).
4. `cargo xtask release` and read the warnings.
5. Push the commit and the tag first (`git push origin main && git push origin v<version>`), so the release is cut from the tagged commit; then `cargo xtask release --publish`.

## Secrets

Nothing in the repo, in CI or in a release asset holds a private key. `cargo xtask secrets` scans every tracked file. GitHub Actions secrets: none are needed; the CI workflow signs nothing and publishes nothing.

## Testing an update locally

`cargo xtask release --test-feed http://127.0.0.1:8000/appcast.xml --as-version 1.0.1` builds a bundle that reads that feed (and only that bundle allows local-network HTTP) into `dist/test-feed/`; serve it with `python3 -m http.server -d dist/test-feed 8000`. Install an older build, open it, and use Check for updates.

## Notes

- If dyld refuses to load Sparkle with a library-validation error, add `com.apple.security.cs.disable-library-validation` to `Onyx.entitlements` and repeat the check.
- The release profile strips symbols, so no dSYM is produced or attached.

## Recorded results (builder run, 2026-12-05, before any identity or update key existed)

| Check | Result |
|---|---|
| `cargo test` for xtask, onyx-diagnostics, onyx-store, onyx-browser, onyx-app-mac | pass |
| `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --check` | pass |
| Windows check for the CI crate list (stub C compiler and `scripts/stub-ar.sh`) | pass for all ten crates |
| `cargo xtask sparkle` (Sparkle 2.10.1, pinned SHA-256) | verified |
| `cargo xtask release` (dry run) | built, ad hoc signed, `codesign --verify --deep --strict` passes, DMG and zip packed, appcast written with a placeholder signature |
| Release binary contains no home path | pass (`strings` finds none; two `CARGO_MANIFEST_DIR` fallbacks made relative in release) |
| `cargo xtask secrets` | clean |
| `onyx --ax-smoke` in a throwaway data folder | pass (30 elements, none unlabelled) |
| `cargo deny check`, `cargo xtask notices` | not run: cargo-deny and cargo-about are not installed |
| `signed_builds_share_one_designated_requirement` (`ONYX_TEST_SIGN=1`) | not run: it creates a temporary keychain |
| `cargo xtask gate` | not run: it opens windows and idles for minutes; part (b) needs full Xcode |
| Camera, Full Disk Access and Keychain probe surviving 1.0.0 to 1.0.1 on a second Mac | not run: needs the identity, the update key and a published release |
