# Releasing

```sh
scripts/release.sh 0.2.0          # sets the version, commits "Release 0.2.0", tags v0.2.0
git push origin main v0.2.0       # the tag runs .github/workflows/release.yml
```

A version with a suffix (`0.2.0-rc.1`) is a pre-release. It gets a GitHub pre-release, the Docker tag `0.2.0-rc.1` only (no `latest`), and the npm dist-tag `next`.

## What a release publishes

| where | what | needs |
|---|---|---|
| GitHub release | `sametra-<target>.tar.gz` (+ `.sha256`, `SHA256SUMS`) for Linux glibc and static musl (x86_64, aarch64); Linux only | nothing |
| `ghcr.io/lupyd/sametra` | `<version>`, `<major>.<minor>`, `latest`; amd64 and arm64, from the static builds | nothing (uses `GITHUB_TOKEN`) |
| Docker Hub `hashtag438/sametra` | the same tags and image | `DOCKERHUB_TOKEN` (skipped with a warning without it) |
| crates.io | `sametra-proto`, `sametra-transport`, `sametra-mcp`, `sametra` | `CARGO_REGISTRY_TOKEN`, or trusted publishing |
| npm | `@lupyd/sametra-linux-{x64,arm64}`, then `@lupyd/sametra` | `NPM_TOKEN`, or trusted publishing |

`install.sh` and `cargo binstall sametra` download the GitHub release builds. A registry with no credentials is skipped with a notice, and the rest of the release still goes out.

## One-time setup

Secrets are repository secrets (Settings → Secrets and variables → Actions → New repository secret), under exactly these names. The workflow passes each one to the step that needs it; a secret never reaches a job unless the workflow names it.

1. **crates.io**: publish the first version with a token. Create one at crates.io/settings/tokens with the `publish-new` and `publish-update` scopes, and store it as the repository secret `CARGO_REGISTRY_TOKEN`. After that, you can switch to trusted publishing (each crate's settings → Trusted Publishing: repository `lupyd/sametra`, workflow `release.yml`) and delete the secret.
2. **npm**: the packages go under the `@lupyd` scope, so the token's account needs publish rights in the `lupyd` organization. Publish the first version with an automation token stored as `NPM_TOKEN`. Then you can add a trusted publisher for each of the three packages (repository `lupyd/sametra`, workflow `release.yml`) and delete the token.
3. **GHCR**: after the first push, make the `sametra` package public (organization → Packages → sametra → settings), so `docker pull` works without logging in.
4. **Docker Hub**: a personal access token of the `hashtag438` account with Read & Write scope, as the secret `DOCKERHUB_TOKEN`. To publish under another account, set the variable `DOCKERHUB_USERNAME`. To publish the image of an existing release again (after renewing the token, say): `gh workflow run docker.yml -f version=1.2.3`.

## Checking before a tag

- New nodes join through `sametra.lupyd.com`, which may run an older release. CI's `compat` job (`scripts/compat-check.sh`) starts the newest released image as the bootstrap and checks that two nodes of the pull request find each other through it and that posts reach all three. Run it locally with `scripts/compat-check.sh target/debug/sametra [IMAGE]`.

- CI (`.github/workflows/ci.yml`) runs on every pull request. It checks formatting, clippy (default and `--no-default-features`), the tests, the web tests and builds, shellcheck, and `scripts/package.sh check`. That last one builds every crate from its own package, as crates.io will.
- Run the release workflow by hand (Actions → release → Run workflow) to build every binary without publishing anything.

## Packaging notes

- `sametra-proto` reads `proto/sametra.proto`, and `sametra` embeds `web/dist`. Neither file is inside the crate's directory, so `scripts/package.sh` copies both in before packaging. The copies are gitignored, and each build script uses its copy only when the repository file is missing, as in a published crate.
- The npm launcher (`npm/sametra/bin/sametra.js`) runs the binary from the platform package. It also sets `SAMETRA_EXE`, so `sametra connect` registers the launcher or `npx -y @lupyd/sametra` with the harness, instead of a path inside `node_modules`.
- The Linux npm packages and the Docker image use the static musl builds, so they work on every distribution.
