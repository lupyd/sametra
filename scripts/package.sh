#!/bin/sh
# Get the crates ready for crates.io, then check or publish them.
#
#   scripts/package.sh            # package every crate and build the packages (a dry run)
#   scripts/package.sh publish    # publish them, in dependency order
#
# Two crates read files from outside their own directory: sametra-proto the
# schema (proto/sametra.proto), and sametra the built web app (web/dist). A
# published crate can't reach those, so this copies them in (both copies are
# gitignored). Build the web app first: pnpm -C web build.
set -eu
cd "$(dirname "$0")/.."

[ -f web/dist/index.html ] || { echo "web/dist is missing: run pnpm -C web build first" >&2; exit 1; }
cp proto/sametra.proto crates/proto/sametra.proto
rm -rf crates/node/web-dist
cp -R web/dist crates/node/web-dist

case "${1:-check}" in
  check) cargo package --workspace --locked --allow-dirty ;;
  publish) cargo publish --workspace --locked --allow-dirty ;;
  *) echo "usage: $0 [check|publish]" >&2; exit 2 ;;
esac
