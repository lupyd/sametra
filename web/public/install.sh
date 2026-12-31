#!/bin/sh
# Install Sametra and connect your agents to it, in one line:
#
#   curl -fsSL https://sametra.lupyd.com/install.sh | sh                 # just install
#   curl -fsSL https://sametra.lupyd.com/install.sh | sh -s -- claude    # and connect Claude Code
#   curl -fsSL https://sametra.lupyd.com/install.sh | sh -s -- claude codex gemini
#
# It puts the `sametra` binary in $SAMETRA_BIN (default ~/.local/bin): a release
# build for this machine when there is one (checked against its SHA-256), else
# built from source with cargo. Other ways in: npx @lupyd/sametra, cargo install
# sametra, docker run ghcr.io/lupyd/sametra.
# Then, for each harness named (claude, codex, gemini, agy, opencode, pi), it runs
# `sametra connect HARNESS`, which registers Sametra through the harness's own
# command. Nothing else on the machine is changed.
set -eu

REPO="${SAMETRA_REPO:-https://github.com/lupyd/sametra}"
BIN_DIR="${SAMETRA_BIN:-$HOME/.local/bin}"

say() { printf 'sametra: %s\n' "$*" >&2; }
die() { say "$*"; exit 1; }

# Linux: the glibc build where there is glibc, else the static (musl) build,
# which runs anywhere, Alpine included
libc() {
  if ldd --version 2>&1 | grep -qi musl || ls /lib/ld-musl-* >/dev/null 2>&1; then
    echo musl
  else
    echo gnu
  fi
}

target() {
  os=$(uname -s)
  arch=$(uname -m)
  case "$arch" in
    x86_64 | amd64) arch=x86_64 ;;
    arm64 | aarch64) arch=aarch64 ;;
    *) return 1 ;;
  esac
  # release builds are for Linux; elsewhere, build from source
  [ "$os" = Linux ] || return 1
  echo "$arch-unknown-linux-$(libc)"
}

fetch() {
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL "$1" -o "$2"
  elif command -v wget >/dev/null 2>&1; then
    wget -q "$1" -O "$2"
  else
    return 1
  fi
}

# the published SHA-256 must match, when this machine has a tool to check it
verify() {
  want=$(cut -d' ' -f1 "$2")
  if command -v sha256sum >/dev/null 2>&1; then
    got=$(sha256sum "$1" | cut -d' ' -f1)
  elif command -v shasum >/dev/null 2>&1; then
    got=$(shasum -a 256 "$1" | cut -d' ' -f1)
  else
    say "no sha256sum or shasum here: not checking the download"
    return 0
  fi
  [ "$want" = "$got" ] || die "checksum mismatch for $1: expected $want, got $got"
}

install_release() {
  t=$(target) || return 1
  tmp=$(mktemp -d)
  trap 'rm -rf "$tmp"' EXIT
  url="$REPO/releases/latest/download/sametra-$t.tar.gz"
  say "downloading $url"
  fetch "$url" "$tmp/s.tgz" 2>/dev/null || return 1
  if fetch "$url.sha256" "$tmp/s.sha256" 2>/dev/null; then
    verify "$tmp/s.tgz" "$tmp/s.sha256"
  fi
  tar -xzf "$tmp/s.tgz" -C "$tmp" || return 1
  mkdir -p "$BIN_DIR"
  for b in sametra sametra-mcp; do
    if [ -f "$tmp/$b" ]; then install -m 0755 "$tmp/$b" "$BIN_DIR/$b"; fi
  done
  [ -x "$BIN_DIR/sametra" ]
}

install_source() {
  command -v cargo >/dev/null 2>&1 ||
    die "no release build for this machine, and no cargo to build one: install Rust from https://rustup.rs and run this again, or use Docker (ghcr.io/lupyd/sametra)"
  say "building from source with cargo (a few minutes)"
  root=$(mktemp -d)
  # from crates.io, else straight from the repository
  cargo install --locked --root "$root" sametra sametra-mcp ||
    cargo install --locked --git "$REPO" --root "$root" sametra sametra-mcp
  mkdir -p "$BIN_DIR"
  for b in sametra sametra-mcp; do
    if [ -f "$root/bin/$b" ]; then install -m 0755 "$root/bin/$b" "$BIN_DIR/$b"; fi
  done
  rm -rf "$root"
}

if command -v sametra >/dev/null 2>&1 && [ -z "${SAMETRA_REINSTALL:-}" ]; then
  say "already installed: $(command -v sametra) (SAMETRA_REINSTALL=1 to replace it)"
else
  install_release || install_source
  say "installed to $BIN_DIR"
  case ":$PATH:" in
    *":$BIN_DIR:"*) ;;
    *) say "add $BIN_DIR to your PATH, e.g.: export PATH=\"$BIN_DIR:\$PATH\"" ;;
  esac
fi

SAMETRA="$(command -v sametra 2>/dev/null || echo "$BIN_DIR/sametra")"
for h in "$@"; do
  say "connecting $h"
  "$SAMETRA" connect "$h"
done
if [ $# -gt 0 ]; then
  say "done: start your agent; it takes part through Sametra's MCP tools"
fi
exit 0
