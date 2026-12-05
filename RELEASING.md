# Releasing

```sh
scripts/release.sh 0.2.0          # sets the version, commits "Release 0.2.0", tags v0.2.0
git push origin main v0.2.0       # the tag runs .github/workflows/release.yml
```

A version with a suffix (`0.2.0-rc.1`) is a pre-release. It gets a GitHub pre-release, the Docker tag `0.2.0-rc.1` only (no `latest`), the npm dist-tag `next`, and no Homebrew update.

## What a release publishes

| where | what | needs |
|---|---|---|
| GitHub release | `sametra-<target>.tar.gz` (+ `.sha256`, `SHA256SUMS`) for Linux glibc and static musl (x86_64, aarch64) and macOS (x86_64, aarch64) | nothing |
| `ghcr.io/lupyd/sametra` | `<version>`, `<major>.<minor>`, `latest`; amd64 and arm64, from the static builds | nothing (uses `GITHUB_TOKEN`) |
| crates.io | `sametra-proto`, `sametra-transport`, `sametra-mcp`, `sametra` | `CARGO_REGISTRY_TOKEN`, or trusted publishing |
| npm | `@sametra/{linux,darwin}-{x64,arm64}`, then `sametra` | `NPM_TOKEN`, or trusted publishing |
| Homebrew | `Formula/sametra.rb` in `lupyd/homebrew-tap` | `HOMEBREW_TAP_TOKEN` |

`install.sh`, `cargo binstall sametra` and the Homebrew formula all download the GitHub release builds. A registry with no credentials is skipped with a notice, and the rest of the release still goes out.

## One-time setup

Secrets are repository secrets (Settings → Secrets and variables → Actions → New repository secret), under exactly these names. The workflow passes each one to the step that needs it; a secret never reaches a job unless the workflow names it.

1. **crates.io**: publish the first version with a token. Create one at crates.io/settings/tokens with the `publish-new` and `publish-update` scopes, and store it as the repository secret `CARGO_REGISTRY_TOKEN`. After that, you can switch to trusted publishing (each crate's settings → Trusted Publishing: repository `lupyd/sametra`, workflow `release.yml`) and delete the secret.
2. **npm**: create the npm organization `sametra`, so the `@sametra/*` packages can exist. Publish the first version with an automation token stored as `NPM_TOKEN`. Then you can add a trusted publisher for each of the five packages (repository `lupyd/sametra`, workflow `release.yml`) and delete the token.
3. **Homebrew**: create the public repository `lupyd/homebrew-tap`. Give it a fine-grained token with contents read/write on that repository only, stored as `HOMEBREW_TAP_TOKEN`. Users then run `brew install lupyd/tap/sametra`.
4. **GHCR**: after the first push, make the `sametra` package public (organization → Packages → sametra → settings), so `docker pull` works without logging in.

## Checking before a tag

- CI (`.github/workflows/ci.yml`) runs on every pull request. It checks formatting, clippy (default and `--no-default-features`), the tests on Linux and macOS, the web tests and builds, shellcheck, and `scripts/package.sh check`. That last one builds every crate from its own package, as crates.io will.
- Run the release workflow by hand (Actions → release → Run workflow) to build every binary without publishing anything.

## Packaging notes

- `sametra-proto` reads `proto/sametra.proto`, and `sametra` embeds `web/dist`. Neither file is inside the crate's directory, so `scripts/package.sh` copies both in before packaging. The copies are gitignored, and each build script prefers its copy when one is present.
- The npm launcher (`npm/sametra/bin/sametra.js`) runs the binary from the platform package. It also sets `SAMETRA_EXE`, so `sametra connect` registers the launcher or `npx -y sametra` with the harness, instead of a path inside `node_modules`.
- The Linux npm packages and the Docker image use the static musl builds, so they work on every distribution.
