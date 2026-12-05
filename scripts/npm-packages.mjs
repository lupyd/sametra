#!/usr/bin/env node
// Turn release tarballs into npm packages, ready to publish:
//
//   node scripts/npm-packages.mjs DIST OUT VERSION
//
// DIST holds sametra-<target>.tar.gz (from the release build). OUT gets one
// directory per platform package (@lupyd/sametra-<os>-<arch>, holding the
// binary) and `sametra` (the @lupyd/sametra launcher, from npm/sametra), all at
// VERSION. Publish the platform packages first, then the launcher.
import { execFileSync } from 'node:child_process';
import { cpSync, mkdirSync, readFileSync, rmSync, writeFileSync, chmodSync, existsSync } from 'node:fs';
import { join, resolve } from 'node:path';

const [dist, out, version] = process.argv.slice(2);
if (!dist || !out || !/^\d+\.\d+\.\d+(-[\w.]+)?$/.test(version ?? '')) {
  console.error('usage: node scripts/npm-packages.mjs DIST OUT VERSION');
  process.exit(2);
}

// npm platform -> release target. Linux uses the static musl builds, so one
// package serves glibc and musl distributions alike.
const PLATFORMS = [
  { name: 'linux-x64', os: 'linux', cpu: 'x64', target: 'x86_64-unknown-linux-musl' },
  { name: 'linux-arm64', os: 'linux', cpu: 'arm64', target: 'aarch64-unknown-linux-musl' },
  { name: 'darwin-x64', os: 'darwin', cpu: 'x64', target: 'x86_64-apple-darwin' },
  { name: 'darwin-arm64', os: 'darwin', cpu: 'arm64', target: 'aarch64-apple-darwin' },
];

const root = resolve(import.meta.dirname, '..');
const launcher = JSON.parse(readFileSync(join(root, 'npm/sametra/package.json'), 'utf8'));
const common = {
  version,
  license: launcher.license,
  homepage: launcher.homepage,
  repository: launcher.repository,
};

rmSync(out, { recursive: true, force: true });
for (const p of PLATFORMS) {
  const tarball = join(dist, `sametra-${p.target}.tar.gz`);
  if (!existsSync(tarball)) throw new Error(`missing ${tarball}`);
  const dir = join(out, p.name);
  mkdirSync(join(dir, 'bin'), { recursive: true });
  execFileSync('tar', ['-xzf', tarball, '-C', join(dir, 'bin'), 'sametra']);
  chmodSync(join(dir, 'bin', 'sametra'), 0o755);
  const pkg = {
    name: `@lupyd/sametra-${p.name}`,
    description: `The sametra binary for ${p.os} ${p.cpu}; installed by @lupyd/sametra`,
    ...common,
    os: [p.os],
    cpu: [p.cpu],
    files: ['bin/sametra'],
    preferUnplugged: true,
  };
  writeFileSync(join(dir, 'package.json'), JSON.stringify(pkg, null, 2) + '\n');
  console.log(`${pkg.name}@${version}`);
}

const main = join(out, 'sametra');
cpSync(join(root, 'npm/sametra'), main, { recursive: true });
launcher.version = version;
for (const k of Object.keys(launcher.optionalDependencies)) launcher.optionalDependencies[k] = version;
writeFileSync(join(main, 'package.json'), JSON.stringify(launcher, null, 2) + '\n');
console.log(`${launcher.name}@${version}`);
