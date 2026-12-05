#!/bin/sh
# Start a release: set the version everywhere, commit, and tag.
#
#   scripts/release.sh 0.2.0
#   git push origin main v0.2.0     # the tag starts .github/workflows/release.yml
#
# The version lives in Cargo.toml (the workspace version and the pins between
# our crates) and npm/sametra/package.json. The release workflow refuses a tag
# that doesn't match Cargo.toml.
set -eu
cd "$(dirname "$0")/.."

v="${1:-}"
echo "$v" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$' ||
  { echo "usage: $0 VERSION (e.g. 0.2.0)" >&2; exit 2; }
[ -z "$(git status --porcelain)" ] || { echo "commit or stash your changes first" >&2; exit 1; }
git rev-parse -q --verify "refs/tags/v$v" >/dev/null && { echo "v$v is already tagged" >&2; exit 1; }

old=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
# workspace version, and the exact pins between our crates
sed -i.bak \
  -e "/^\[workspace.package\]/,/^\[/s/^version = \"$old\"/version = \"$v\"/" \
  -e "s/\(sametra-[a-z]* = { path = [^}]*version = \"=\)$old\"/\1$v\"/" \
  Cargo.toml
rm Cargo.toml.bak
node -e '
  const fs = require("fs"), f = "npm/sametra/package.json", v = process.argv[1];
  const p = JSON.parse(fs.readFileSync(f, "utf8"));
  p.version = v;
  for (const k of Object.keys(p.optionalDependencies)) p.optionalDependencies[k] = v;
  fs.writeFileSync(f, JSON.stringify(p, null, 2) + "\n");
' "$v"
cargo update --workspace --quiet

git add Cargo.toml Cargo.lock npm/sametra/package.json
git commit -q -m "Release $v"
git tag -a "v$v" -m "Sametra $v"
echo "tagged v$v ($old -> $v). Push it: git push origin HEAD v$v"
