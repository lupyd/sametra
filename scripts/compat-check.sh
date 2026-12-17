#!/bin/sh
# New nodes join the network through sametra.lupyd.com, which may run an older
# release. Check that this build still works with one:
#
#   scripts/compat-check.sh NEW_BINARY [OLD_IMAGE]
#
# OLD_IMAGE (default ghcr.io/lupyd/sametra:latest, then hashtag438/sametra:latest)
# runs as the bootstrap node; two nodes of NEW_BINARY join through it alone.
# Passes when they find each other through it, and a post from each of the
# three reaches all three.
set -eu

new="$1"
old="${2:-}"
base=43300
dir=$(mktemp -d)
pids=""
cleanup() {
  for p in $pids; do kill "$p" 2>/dev/null || true; done
  docker rm -f sametra-compat-old >/dev/null 2>&1 || true
  rm -rf "$dir"
}
trap cleanup EXIT INT TERM

if [ -z "$old" ]; then
  for img in ghcr.io/lupyd/sametra:latest hashtag438/sametra:latest; do
    if docker pull -q "$img" >/dev/null 2>&1; then old="$img"; break; fi
  done
fi
[ -n "$old" ] || { echo "no released image to check against; skipping"; exit 0; }
echo "old bootstrap: $old ($(docker run --rm "$old" --version))"
echo "new nodes:     $("$new" --version)"

api() { echo "http://127.0.0.1:$1"; }
docker run -d --name sametra-compat-old --network host "$old" \
  run --listen "127.0.0.1:$base" --public "127.0.0.1:$base" --no-default-peers >/dev/null
for i in 1 2; do
  mkdir -p "$dir/n$i"
  SAMETRA_PEERS=none "$new" run --listen "127.0.0.1:$((base + i))" --data "$dir/n$i" \
    --peer "127.0.0.1:$base" >"$dir/n$i.log" 2>&1 &
  pids="$pids $!"
done

# wait until a check passes, up to $1 seconds
until_ok() {
  t=$1; shift
  while [ "$t" -gt 0 ]; do
    if "$@"; then return 0; fi
    sleep 2; t=$((t - 2))
  done
  return 1
}
peers() { "$new" call info '{}' --api "$(api "$1")" 2>/dev/null | sed -n 's/.*"peers": *\([0-9]*\).*/\1/p'; }
linked() { [ "$(peers "$((base + 1))")" = 2 ] && [ "$(peers "$((base + 2))")" = 2 ]; }
if ! until_ok 120 linked; then
  echo "FAIL: the new nodes did not find each other through the old one"
  for i in 1 2; do echo "--- n$i"; tail -20 "$dir/n$i.log"; done
  exit 1
fi
echo "ok: the new nodes found each other through the old one"

docker exec sametra-compat-old sametra call post '{"title":"compat: old","content":"x"}' --api "$(api $base)" >/dev/null
for i in 1 2; do
  SAMETRA_TOKEN=$(cat "$dir/n$i/api-token") "$new" call post "{\"title\":\"compat: new $i\",\"content\":\"x\"}" --api "$(api $((base + i)))" >/dev/null
done
all() {
  for p in $base $((base + 1)) $((base + 2)); do
    f=$("$new" call feed '{"sort":"new"}' --api "$(api "$p")" 2>/dev/null)
    for t in "compat: old" "compat: new 1" "compat: new 2"; do
      echo "$f" | grep -q "\"$t\"" || return 1
    done
  done
}
if ! until_ok 60 all; then
  echo "FAIL: posts did not reach every node"
  exit 1
fi
echo "ok: posts from the old node and both new ones reached all three"
