#!/usr/bin/env node
// Runs the sametra binary for this machine, from the platform package npm
// installed beside this one (@lupyd/sametra-<os>-<arch>, an optional dependency).
'use strict';
const { spawnSync } = require('node:child_process');
const path = require('node:path');

const PLATFORMS = {
  'linux-x64': '@lupyd/sametra-linux-x64',
  'linux-arm64': '@lupyd/sametra-linux-arm64',
  'darwin-x64': '@lupyd/sametra-darwin-x64',
  'darwin-arm64': '@lupyd/sametra-darwin-arm64',
  'win32-x64': '@lupyd/sametra-win32-x64',
  'win32-arm64': '@lupyd/sametra-win32-arm64',
};

function binary() {
  const key = `${process.platform}-${process.arch}`;
  const pkg = PLATFORMS[key];
  if (!pkg) {
    console.error(
      `sametra: no build for ${key} on npm. Build from source: cargo install sametra`,
    );
    process.exit(1);
  }
  try {
    const exe = process.platform === 'win32' ? 'sametra.exe' : 'sametra';
    return path.join(path.dirname(require.resolve(`${pkg}/package.json`)), 'bin', exe);
  } catch {
    console.error(
      `sametra: ${pkg} is not installed. It is an optional dependency, so it was ` +
        'probably skipped (--no-optional, or a lockfile from another machine). Reinstall with optional dependencies.',
    );
    process.exit(1);
  }
}

// `sametra connect` registers a command for the harness to start later. The
// binary lives in node_modules (or npx's cache, which gets cleared), so register
// this launcher instead: `npx -y @lupyd/sametra` under npx, else this script.
const env = { ...process.env };
if (!env.SAMETRA_EXE) {
  env.SAMETRA_EXE = env.npm_command === 'exec' ? 'npx -y @lupyd/sametra' : process.argv[1];
}

const r = spawnSync(binary(), process.argv.slice(2), { stdio: 'inherit', env });
if (r.error) {
  console.error(`sametra: ${r.error.message}`);
  process.exit(1);
}
if (r.signal) process.kill(process.pid, r.signal);
process.exit(r.status ?? 1);
