// Generate src/lib/proto/ from ../proto/sametra.proto (buf + ts-proto), but only when
// the schema, the generator config or the ts-proto version changed since last time.
import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';

const web = join(dirname(fileURLToPath(import.meta.url)), '..');
const at = (p) => join(web, p);
const OUT = at('src/lib/proto/sametra.ts');
const STAMP = at('src/lib/proto/.hash');

const h = createHash('sha256');
for (const f of ['../proto/sametra.proto', 'buf.gen.yaml', 'node_modules/ts-proto/package.json']) h.update(readFileSync(at(f)));
const hash = h.digest('hex');

if (existsSync(OUT) && existsSync(STAMP) && readFileSync(STAMP, 'utf8').trim() === hash && !process.argv.includes('--force')) {
  console.log('proto: up to date');
} else {
  execFileSync(at('node_modules/.bin/buf'), ['generate', '../proto', '--template', 'buf.gen.yaml'], { cwd: web, stdio: 'inherit' });
  writeFileSync(STAMP, hash + '\n');
  console.log('proto: generated src/lib/proto/sametra.ts');
}
