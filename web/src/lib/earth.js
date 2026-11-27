// Build time only (imported from .astro frontmatter): the landing page's globe,
// scripted. Everything is decided here, once, so the browser only replays it:
//
// - land: points of a Fibonacci sphere that fall on land (Natural Earth 1:110m,
//   via world-atlas), as base64 int16 pairs (lon, lat in hundredths of a degree);
// - nodes: places on every inhabited continent and one land point in ten;
// - the mesh: each node linked to its three nearest within ~1700 km;
// - the groups: networks already at work on a problem each, a hub and members
//   (mostly near, some far, many in several groups at once) with links between
//   them. In its turn a group grows stronger: new members join, its links carry
//   more. Hubs of groups whose turns overlap are kept apart.
// - every link's great-circle arc, as points (same int16 encoding).
//
// The film lasts exactly one turn of the globe, so where everything is on the
// sphere at any moment is known here: each hub is picked to face the viewer for
// its group's turn, starting clear of the text on the left, and each group
// settles back to how it began only once its hub has gone round the back.
//
// Seeded, so every build draws the same film. A demo, not live data.
import { geoContains, geoDistance, geoInterpolate } from 'd3-geo';
import { feature } from 'topojson-client';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';

const POINTS = 16000;
/** the centre of the globe as [lon, lat] when the film starts; it turns west, once per PERIOD */
export const VIEW = [28, 16];
/** the film loops every PERIOD ms (one turn, 4° a second), with GROUPS groups spread over it */
const PERIOD = 90000;
const GROUPS = 18;

export const PLACES = [
  ['Lagos', 3.4, 6.5], ['Nairobi', 36.8, -1.3], ['Kinshasa', 15.3, -4.3], ['Addis Ababa', 38.7, 9.0], ['Accra', -0.2, 5.6],
  ['Cape Town', 18.4, -33.9], ['Cairo', 31.2, 30.0], ['Casablanca', -7.6, 33.6], ['Dakar', -17.4, 14.7], ['Kampala', 32.6, 0.3],
  ['London', -0.1, 51.5], ['Paris', 2.35, 48.9], ['Berlin', 13.4, 52.5], ['Stockholm', 18.1, 59.3], ['Reykjavik', -21.9, 64.1],
  ['Madrid', -3.7, 40.4], ['Warsaw', 21.0, 52.2], ['Kyiv', 30.5, 50.4], ['Istanbul', 29.0, 41.0], ['Zurich', 8.5, 47.4],
  ['Tehran', 51.4, 35.7], ['Riyadh', 46.7, 24.7], ['Karachi', 67.0, 24.9], ['Delhi', 77.2, 28.6], ['Bengaluru', 77.6, 13.0],
  ['Dhaka', 90.4, 23.8], ['Kathmandu', 85.3, 27.7], ['Almaty', 76.9, 43.2], ['Novosibirsk', 82.9, 55.0], ['Ulaanbaatar', 106.9, 47.9],
  ['Beijing', 116.4, 39.9], ['Shanghai', 121.5, 31.2], ['Shenzhen', 114.1, 22.5], ['Seoul', 127.0, 37.6], ['Tokyo', 139.7, 35.7],
  ['Kyoto', 135.8, 35.0], ['Taipei', 121.6, 25.0], ['Manila', 121.0, 14.6], ['Hanoi', 105.8, 21.0], ['Bangkok', 100.5, 13.8],
  ['Singapore', 103.8, 1.35], ['Jakarta', 106.8, -6.2], ['Sydney', 151.2, -33.9], ['Perth', 115.9, -32.0], ['Auckland', 174.8, -36.8],
  ['Port Moresby', 147.2, -9.4], ['Suva', 178.4, -18.1], ['Vancouver', -123.1, 49.3], ['San Francisco', -122.4, 37.8], ['Mexico City', -99.1, 19.4],
  ['Houston', -95.4, 29.8], ['Chicago', -87.6, 41.9], ['Toronto', -79.4, 43.7], ['Boston', -71.1, 42.4], ['Atlanta', -84.4, 33.7],
  ['Anchorage', -149.9, 61.2], ['Havana', -82.4, 23.1], ['Bogotá', -74.1, 4.7], ['Lima', -77.0, -12.0], ['Quito', -78.5, -0.2],
  ['Manaus', -60.0, -3.1], ['São Paulo', -46.6, -23.6], ['Recife', -34.9, -8.1], ['Buenos Aires', -58.4, -34.6], ['Santiago', -70.7, -33.4],
  ['Montevideo', -56.2, -34.9], ['Nuuk', -51.7, 64.2], ['Honolulu', -157.9, 21.3],
  ['Abuja', 7.5, 9.1], ['Kigali', 30.1, -1.95], ['Lusaka', 28.3, -15.4], ['Antananarivo', 47.5, -18.9], ['Tunis', 10.2, 36.8],
  ['Khartoum', 32.5, 15.6], ['Dar es Salaam', 39.3, -6.8], ['Harare', 31.05, -17.8], ['Luanda', 13.2, -8.8], ['Bamako', -8.0, 12.6],
  ['Edinburgh', -3.2, 55.95], ['Dublin', -6.3, 53.35], ['Lisbon', -9.1, 38.7], ['Rome', 12.5, 41.9], ['Athens', 23.7, 37.98],
  ['Helsinki', 24.9, 60.2], ['Prague', 14.4, 50.1], ['Bucharest', 26.1, 44.4], ['Tbilisi', 44.8, 41.7], ['Yerevan', 44.5, 40.2],
  ['Tel Aviv', 34.8, 32.1], ['Doha', 51.5, 25.3], ['Tashkent', 69.2, 41.3], ['Lahore', 74.3, 31.5], ['Mumbai', 72.9, 19.1],
  ['Pune', 73.9, 18.5], ['Chennai', 80.3, 13.1], ['Kolkata', 88.4, 22.6], ['Colombo', 79.9, 6.9], ['Yangon', 96.2, 16.8],
  ['Kuala Lumpur', 101.7, 3.1], ['Ho Chi Minh City', 106.7, 10.8], ['Chengdu', 104.1, 30.7], ['Wuhan', 114.3, 30.6], ['Osaka', 135.5, 34.7],
  ['Sapporo', 141.35, 43.06], ['Busan', 129.1, 35.2], ['Brisbane', 153.0, -27.5], ['Melbourne', 145.0, -37.8], ['Darwin', 130.8, -12.5],
  ['Wellington', 174.8, -41.3], ['Seattle', -122.3, 47.6], ['Los Angeles', -118.2, 34.05], ['Denver', -105.0, 39.7], ['Austin', -97.7, 30.3],
  ['Montreal', -73.6, 45.5], ['New York', -74.0, 40.7], ['Miami', -80.2, 25.8], ['Guadalajara', -103.3, 20.7], ['San José', -84.1, 9.9],
  ['Caracas', -66.9, 10.5], ['La Paz', -68.1, -16.5], ['Asunción', -57.6, -25.3], ['Brasília', -47.9, -15.8], ['Córdoba', -64.2, -31.4],
];


// What the groups work on, and its field.
export const PROBLEMS = [
  ['Drought-tolerant cassava', 'Agriculture'], ['Antibiotics that still work', 'Medicine'], ['Storing a week of solar power', 'Energy'],
  ['Bounded gaps between primes', 'Number theory'], ['Sepsis caught six hours earlier', 'Medicine'], ['Is Navier–Stokes always smooth?', 'Analysis'],
  ['A superconductor at room temperature', 'Physics'], ['Why the reef bleached early', 'Ecology'], ['A faster matrix multiplication', 'Algorithms'],
  ['What dark matter is made of', 'Astrophysics'], ['Clean water for a few cents a litre', 'Engineering'], ['The Collatz conjecture, further', 'Number theory'],
  ['A malaria vaccine without a cold chain', 'Medicine'], ['Why the Hubble constant disagrees', 'Cosmology'], ['Ramsey number R(5,5)', 'Combinatorics'],
  ['Floods forecast a week out', 'Climate'], ['How a memory is stored', 'Neuroscience'], ['Fusion plasma that stays stable', 'Physics'],
  ['Insulin at a tenth of the price', 'Chemistry'], ['Quantum error correction at scale', 'Computing'], ['Classifying knots by invariants', 'Topology'],
  ['Soil that keeps its carbon', 'Agriculture'], ['The mass of the neutrino', 'Particle physics'], ['Optimal error-correcting codes', 'Information theory'],
  ['Earthquake warnings in seconds', 'Geophysics'], ['How life began: the first replicators', 'Chemistry'], ['P versus NP', 'Complexity'],
  ['Batteries without cobalt', 'Materials'], ['Ice loss under Antarctic shelves', 'Glaciology'], ['Folding of membrane proteins', 'Biology'],
  ['Desalination on less power', 'Engineering'], ['Mapping the gut microbiome', 'Biology'], ['Prime factors of Fermat numbers', 'Number theory'],
  ['A blood test for early dementia', 'Medicine'], ['Exoplanet atmospheres, read', 'Astronomy'], ['Wildfire spread, street by street', 'Climate'],
  ['Crops that need less nitrogen', 'Agriculture'], ['Proofs a computer can check', 'Logic'], ['Plastic that soil can digest', 'Chemistry'],
  ['Turbulence in a pipe', 'Fluid dynamics'], ['Cheaper tuberculosis tests', 'Medicine'], ['Gravitational waves from the early universe', 'Cosmology'],
];


function rng(seed) {
  return () => {
    seed |= 0; seed = (seed + 0x6d2b79f5) | 0;
    let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}
const rad = Math.PI / 180;
const unit = ([lon, lat]) => [Math.cos(lat * rad) * Math.cos(lon * rad), Math.cos(lat * rad) * Math.sin(lon * rad), Math.sin(lat * rad)];
const dot = (a, b) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];

let cached = null;
export function scene() {
  return (cached ??= build());
}

function build() {
  const rand = rng(424242);
  const topo = JSON.parse(readFileSync(createRequire(import.meta.url).resolve('world-atlas/land-110m.json'), 'utf8'));
  const land = feature(topo, topo.objects.land);
  const golden = Math.PI * (3 - Math.sqrt(5));
  const dots = [];
  for (let i = 0; i < POINTS; i++) {
    const y = 1 - (2 * (i + 0.5)) / POINTS;
    const lat = (Math.asin(y) * 180) / Math.PI;
    const lon = ((((i * golden * 180) / Math.PI) % 360) + 540) % 360 - 180;
    if (lat < -60) continue;
    if (geoContains(land, [lon, lat])) dots.push([Math.round(lon * 100) / 100, Math.round(lat * 100) / 100]);
  }

  // nodes
  const nodes = PLACES.map(([, lon, lat], i) => ({ p: [lon, lat], hue: i % 6, named: true }));
  dots.forEach((p, i) => { if (i % 10 === 3) nodes.push({ p, hue: i % 6, named: false }); });
  nodes.forEach((n) => (n.v = unit(n.p)));

  // the mesh
  const mesh = [];
  const seen = new Set();
  nodes.forEach((a, i) => {
    const near = [];
    nodes.forEach((b, j) => { const d = dot(a.v, b.v); if (i !== j && d > 0.965) near.push([d, j]); });
    near.sort((x, y) => y[0] - x[0]);
    for (const [, j] of near.slice(0, 3)) {
      const key = Math.min(i, j) * 100000 + Math.max(i, j);
      if (!seen.has(key)) { seen.add(key); mesh.push(i, j); }
    }
  });

  // the groups, against the turning view: the frame (centre c, east e) at film time τ
  const frame = (tau) => {
    const lon = VIEW[0] - (360 * tau) / PERIOD;
    const l = lon * rad, p = VIEW[1] * rad;
    return { c: unit([lon, VIEW[1]]), e: [-Math.sin(l), Math.cos(l), 0], u: [-Math.sin(p) * Math.cos(l), -Math.sin(p) * Math.sin(l), Math.cos(p)] };
  };
  const depth = (n, tau) => dot(n.v, frame(tau).c);
  const groups = [];
  const arcs = [];
  const overlaps = (a, b) => {
    const d = Math.abs(a.s - b.s);
    return Math.min(d, PERIOD - d) < Math.max(a.d, b.d);
  };
  for (let g = 0; g < GROUPS; g++) {
    const s = Math.round((g * PERIOD) / GROUPS);
    const d = Math.round(15000 + rand() * 6000);
    const now = groups.filter((o) => overlaps(o, { s, d }));
    // a hub that starts clear of the text (east of the left edge) and is still
    // well in front when its group dissolves
    const start = frame(s);
    const fits = (i) => depth(nodes[i], s) > 0.45 && dot(nodes[i].v, start.e) > -0.3 && dot(nodes[i].v, start.e) < 0.25 && depth(nodes[i], s + d) > 0.3 && Math.abs(dot(nodes[i].v, start.u)) < 0.7;
    let hubs = nodes.map((n, i) => i).filter((i) => nodes[i].named && fits(i));
    if (!hubs.length) hubs = nodes.map((n, i) => i).filter(fits); // over the ocean-heavy side: any node
    if (!hubs.length) {
      // nothing fits: the node that stays most in front
      const front = (i) => Math.min(depth(nodes[i], s), depth(nodes[i], s + d));
      hubs = [nodes.reduce((b, n, i) => (front(i) > front(b) ? i : b), 0)];
    }
    const free = hubs.filter((h) => now.every((o) => o.hub !== h && geoDistance(nodes[o.hub].p, nodes[h].p) > 0.45));
    const hub = (free.length ? free : hubs)[(rand() * (free.length || hubs.length)) | 0];
    const pool = nodes.map((n, i) => i).filter((i) => i !== hub && depth(nodes[i], s + 500) > 0.1 && depth(nodes[i], s + d / 2) > 0.15);
    const near = pool.filter((i) => geoDistance(nodes[i].p, nodes[hub].p) < 0.55);
    const busy = new Set(now.flatMap((o) => [o.hub, ...o.m]));
    const region = pool.filter((i) => busy.has(i) && geoDistance(nodes[i].p, nodes[hub].p) < 1.0);
    const count = 6 + ((rand() * 6) | 0);
    const m = [];
    for (let tries = 0; m.length < count && tries < 80; tries++) {
      const r = rand();
      const from = r < 0.35 && region.length ? region : r < 0.87 && near.length ? near : pool;
      const x = from[(rand() * from.length) | 0];
      if (x !== undefined && !m.includes(x)) m.push(x);
    }
    const ties = [];
    m.forEach((x, i) => { if (i > 0 && rand() < 0.45) ties.push([x, m[(rand() * i) | 0]]); });
    const [t, f] = PROBLEMS[(g * 7 + 3) % PROBLEMS.length];
    // links: each member to the hub, and ties between members; [from, to, joins
    // at (ms into the group's turn; -1: there from the start), arc offset, arc points].
    // Most members are there already; the rest join during the turn
    const links = [];
    const k0 = Math.ceil(m.length * 0.6);
    const joins = m.map((x, k) => (k < k0 ? -1 : Math.round(d * 0.12 + ((k - k0) * d * 0.5) / Math.max(1, m.length - k0))));
    const link = (a, b, at) => {
      const pa = nodes[a].p, pb = nodes[b].p;
      const steps = Math.max(4, Math.round(geoDistance(pa, pb) * 14));
      const f = geoInterpolate(pa, pb);
      links.push([a, b, at, arcs.length / 2, steps + 1]);
      for (let j = 0; j <= steps; j++) { const [lon, lat] = f(j / steps); arcs.push(Math.round(lon * 100), Math.round(lat * 100)); }
    };
    m.forEach((x, k) => link(x, hub, joins[k]));
    for (const [x, y] of ties) {
      const at = Math.max(joins[m.indexOf(x)], joins[m.indexOf(y)]);
      link(x, y, at < 0 ? -1 : at + 400);
    }
    // when the hub is round the back, the group quietly returns to how it began
    let r = d;
    while (r < PERIOD - 1000 && depth(nodes[hub], s + r) > -0.1) r += 250;
    groups.push({ t, f, h: g % 6, hub, m, links, s, d, r });
  }

  const ints = dots.flatMap(([lon, lat]) => [Math.round(lon * 100), Math.round(lat * 100)]);
  return {
    land: Buffer.from(new Int16Array(ints).buffer).toString('base64'),
    arcs: Buffer.from(new Int16Array(arcs).buffer).toString('base64'),
    nodes: nodes.flatMap((n) => [Math.round(n.p[0] * 100) / 100, Math.round(n.p[1] * 100) / 100, n.hue, n.named ? 1 : 0]),
    mesh,
    groups,
    view: VIEW,
    period: PERIOD,
  };
}
