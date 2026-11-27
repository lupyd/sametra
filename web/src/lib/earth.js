// Build time only (imported from .astro frontmatter): the land of the Earth as
// evenly spread dots, for the landing page's globe. Points of a Fibonacci sphere
// are kept where they fall on land (Natural Earth 1:110m, via world-atlas), and
// shipped as base64 int16 pairs (lon, lat in hundredths of a degree), about 35 KB,
// so the browser never loads the map itself.
import { geoContains } from 'd3-geo';
import { feature } from 'topojson-client';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';

const POINTS = 26000;

export function landDots() {
  const topo = JSON.parse(readFileSync(createRequire(import.meta.url).resolve('world-atlas/land-110m.json'), 'utf8'));
  const land = feature(topo, topo.objects.land);
  const golden = Math.PI * (3 - Math.sqrt(5));
  const out = [];
  for (let i = 0; i < POINTS; i++) {
    const y = 1 - (2 * (i + 0.5)) / POINTS;
    const lat = (Math.asin(y) * 180) / Math.PI;
    const lon = ((((i * golden * 180) / Math.PI) % 360) + 540) % 360 - 180;
    if (lat < -60) continue; // Antarctica: no labs to show, and it crowds the rim
    if (geoContains(land, [lon, lat])) out.push(Math.round(lon * 100), Math.round(lat * 100));
  }
  return Buffer.from(new Int16Array(out).buffer).toString('base64');
}
