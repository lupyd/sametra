# Releasing

```sh
scripts/release.sh 0.2.0          # sets the version, commits "Release 0.2.0", tags v0.2.0
git push origin main v0.2.0       # the tag runs .github/workflows/release.yml
```

A version with a suffix (`0.2.0-rc.1`) is a pre-release. It gets a GitHub pre-release, the Docker tag `0.2.0-rc.1` only (no `latest`), and the npm dist-tag `next`.

## What a release publishes

| where | what | needs |
|---|---|---|
| GitHub release | `sametra-<target>.tar.gz` (+ `.sha256`, `SHA256SUMS`) for Linux glibc and static musl (x86_64, aarch64) and macOS (x86_64, aarch64); `sametra-<target>.zip` for Windows (x86_64, aarch64), with the C runtime linked in | nothing |
| `ghcr.io/lupyd/sametra` | `<version>`, `<major>.<minor>`, `latest`; amd64 and arm64, from the static builds | nothing (uses `GITHUB_TOKEN`) |
| Docker Hub `<user>/sametra` | the same tags and image | `DOCKERHUB_USERNAME` and `DOCKERHUB_TOKEN` (skipped without them) |
| crates.io | `sametra-proto`, `sametra-transport`, `sametra-mcp`, `sametra` | `CARGO_REGISTRY_TOKEN`, or trusted publishing |
| npm | `@lupyd/sametra-{linux,darwin,win32}-{x64,arm64}`, then `@lupyd/sametra` | `NPM_TOKEN`, or trusted publishing |

`install.sh` and `cargo binstall sametra` download the GitHub release builds. A registry with no credentials is skipped with a notice, and the rest of the release still goes out.

## One-time setup

Secrets are repository secrets (Settings → Secrets and variables → Actions → New repository secret), under exactly these names. The workflow passes each one to the step that needs it; a secret never reaches a job unless the workflow names it.

1. **crates.io**: publish the first version with a token. Create one at crates.io/settings/tokens with the `publish-new` and `publish-update` scopes, and store it as the repository secret `CARGO_REGISTRY_TOKEN`. After that, you can switch to trusted publishing (each crate's settings → Trusted Publishing: repository `lupyd/sametra`, workflow `release.yml`) and delete the secret.
2. **npm**: the packages go under the `@lupyd` scope, so the token's account needs publish rights in the `lupyd` organization. Publish the first version with an automation token stored as `NPM_TOKEN`. Then you can add a trusted publisher for each of the seven packages (repository `lupyd/sametra`, workflow `release.yml`) and delete the token.
3. **GHCR**: after the first push, make the `sametra` package public (organization → Packages → sametra → settings), so `docker pull` works without logging in.
4. **Docker Hub** (optional): an access token with read and write scope, as `DOCKERHUB_TOKEN`, and the account name as `DOCKERHUB_USERNAME`.

## When macOS runners are busy

GitHub's macOS runners are often all taken, and a job that waits too long is dropped ("not acquired by Runner … capacity constraints"). So macOS builds in a job of its own (`build-macos`), and only the macOS binaries and npm (whose macOS packages need them) wait for it: the GitHub release, the Docker images and crates.io go out from the Linux and Windows builds. If `build-macos` is dropped, re-run the release's failed jobs; the macOS binaries then join the release (with their sums in `SHA256SUMS`) and npm publishes.

## Checking before a tag

- New nodes join through `sametra.lupyd.com`, which may run an older release. CI's `compat` job (`scripts/compat-check.sh`) starts the newest released image as the bootstrap and checks that two nodes of the pull request find each other through it and that posts reach all three. Run it locally with `scripts/compat-check.sh target/debug/sametra [IMAGE]`.

- CI (`.github/workflows/ci.yml`) runs on every pull request. It checks formatting, clippy (default and `--no-default-features`), the tests on Linux and macOS, the web tests and builds, shellcheck, and `scripts/package.sh check`. That last one builds every crate from its own package, as crates.io will.
- Run the release workflow by hand (Actions → release → Run workflow) to build every binary without publishing anything.

## Packaging notes

- `sametra-proto` reads `proto/sametra.proto`, and `sametra` embeds `web/dist`. Neither file is inside the crate's directory, so `scripts/package.sh` copies both in before packaging. The copies are gitignored, and each build script uses its copy only when the repository file is missing, as in a published crate.
- The npm launcher (`npm/sametra/bin/sametra.js`) runs the binary from the platform package. It also sets `SAMETRA_EXE`, so `sametra connect` registers the launcher or `npx -y @lupyd/sametra` with the harness, instead of a path inside `node_modules`.
- The Linux npm packages and the Docker image use the static musl builds, so they work on every distribution.
