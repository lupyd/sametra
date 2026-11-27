// The landing page's globe: the Earth's land as dots, slowly turning, covered in
// nodes. Every node is linked to its neighbours (a faint mesh, with gossip
// pulsing along it), and problems are groups of nodes around the world working
// together: links in the problem's colour, contributions travelling to its hub.
// Nodes belong to several problems at once, shown as a ring with a segment per
// problem. An illustration of the network's shape, not live data. Canvas 2D with
// d3-geo's orthographic projection; drag to turn it. Respects reduced motion (one
// still frame) and stops drawing while off screen.
//
// Kept light: an orthographic projection by hand from unit vectors (d3-geo only
// interpolates arcs, once, when they form), land dots in four batched paths,
// idle nodes batched by colour, and at most 30 frames a second.
import { geoInterpolate, geoDistance } from 'd3-geo';

// Places on every inhabited continent, where groups gather (never shown by name).
const PLACES = [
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

// What crosses between them: the kind of problem the network is for, and its field.
const PROBLEMS = [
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

const css = (name) => getComputedStyle(document.documentElement).getPropertyValue(name).trim();

/** `avoid`: an element over the globe (the headline) that arcs and labels keep
 *  clear of; `clip`: the element whose box crops the globe. */
export function globe(canvas, { avoid, clip } = {}) {
  const ctx = canvas.getContext('2d');
  const still = matchMedia('(prefers-reduced-motion: reduce)').matches;
  const rad = Math.PI / 180;
  const unit = ([lon, lat]) => [Math.cos(lat * rad) * Math.cos(lon * rad), Math.cos(lat * rad) * Math.sin(lon * rad), Math.sin(lat * rad)];

  // land dots as unit vectors
  const raw = decode(canvas.dataset.dots);
  const land = new Float32Array((raw.length / 2) * 3);
  for (let i = 0; i < raw.length / 2; i++) land.set(unit([raw[2 * i] / 100, raw[2 * i + 1] / 100]), i * 3);

  let C = {};
  const colors = () => {
    C = { ink: css('--ink'), mute: css('--mute'), line: css('--line'), bg: css('--bg'), panel: css('--panel'), acc: css('--acc'), hues: ['--s1', '--s2', '--s3', '--s4', '--s5', '--s6'].map(css), human: css('--human') };
  };
  colors();
  new MutationObserver(colors).observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme'] });
  matchMedia('(prefers-color-scheme: dark)').addEventListener('change', colors);

  // ---- view: size, the visible part, and the projection ----------------------
  let W = 0, H = 0, R = 0, dpr = 1, cx = 0, cy = 0;
  let view = { left: 0, right: 0, top: 0, bottom: 0 };
  // the part of the canvas a person actually sees, beside the text
  const measure = () => {
    const r = canvas.getBoundingClientRect();
    const box = clip ? clip.getBoundingClientRect() : { left: 0, right: innerWidth, top: r.top, bottom: r.bottom };
    const side = avoid && avoid.getBoundingClientRect();
    const overlaps = side && side.right > r.left && side.bottom > r.top && side.top < r.bottom;
    view = {
      left: Math.max(0, Math.max(box.left, 0) - r.left, overlaps ? side.right + 24 - r.left : 0),
      right: Math.min(W, Math.min(box.right, innerWidth) - r.left - 12),
      top: Math.max(0, box.top - r.top + 12),
      bottom: Math.min(H, box.bottom - r.top - 12),
    };
  };
  const size = () => {
    const r = canvas.getBoundingClientRect();
    dpr = Math.min(devicePixelRatio || 1, 1.5);
    W = r.width; H = r.height;
    canvas.width = Math.round(W * dpr); canvas.height = Math.round(H * dpr);
    R = Math.min(W, H) * 0.42;
    cx = W / 2; cy = H / 2;
    measure();
  };
  size();
  new ResizeObserver(() => { size(); if (still) frame(STILL); }).observe(canvas);

  // rotation as the view's centre [lon, lat]; c is it as a unit vector, e and u
  // the screen's east and up: orthographic, north up
  let centre = [20, 18];
  let c = [0, 0, 1], e = [1, 0, 0], u = [0, 1, 0];
  const orient = () => {
    c = unit(centre);
    const l = centre[0] * rad, p = centre[1] * rad;
    e = [-Math.sin(l), Math.cos(l), 0];
    u = [-Math.sin(p) * Math.cos(l), -Math.sin(p) * Math.sin(l), Math.cos(p)];
  };
  orient();
  // screen x, y and depth (> 0: facing us) of a unit vector
  const at = (v) => [cx + R * (v[0] * e[0] + v[1] * e[1] + v[2] * e[2]), cy - R * (v[0] * u[0] + v[1] * u[1] + v[2] * u[2]), v[0] * c[0] + v[1] * c[1] + v[2] * c[2]];
  const depth = (v) => v[0] * c[0] + v[1] * c[1] + v[2] * c[2];

  let drag = null;
  canvas.addEventListener('pointerdown', (ev) => { drag = { x: ev.clientX, y: ev.clientY, centre: [...centre] }; canvas.setPointerCapture(ev.pointerId); });
  canvas.addEventListener('pointermove', (ev) => {
    if (!drag) return;
    centre = [drag.centre[0] - (ev.clientX - drag.x) * 0.25, Math.max(-50, Math.min(50, drag.centre[1] + (ev.clientY - drag.y) * 0.25))];
    orient();
    if (still) frame(STILL);
  });
  const up = () => (drag = null);
  canvas.addEventListener('pointerup', up);
  canvas.addEventListener('pointercancel', up);

  const onScreen = (nd) => {
    const [x, y, z] = at(nd.v);
    return z > 0.2 && x > view.left && x < view.right && y > view.top && y < view.bottom;
  };

  // ---- nodes: named places, and one land dot in eight ------------------------
  const nodes = PLACES.map(([name, lon, lat], i) => ({ name, p: [lon, lat], hue: i % 6, hit: 0, in: [] }));
  for (let i = 0; i < raw.length / 2; i++) {
    if (((i * 2654435761) >>> 0) % 8 === 0) nodes.push({ name: null, p: [raw[2 * i] / 100, raw[2 * i + 1] / 100], hue: i % 6, hit: 0, in: [] });
  }
  for (const nd of nodes) nd.v = unit(nd.p);
  const named = nodes.filter((nd) => nd.name);

  // ---- the mesh: each node linked to its three nearest within ~1700 km --------
  const mesh = [];
  {
    const seen = new Set();
    for (let i = 0; i < nodes.length; i++) {
      const a = nodes[i].v;
      const near = [];
      for (let j = 0; j < nodes.length; j++) {
        const b = nodes[j].v;
        const d = a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        if (i !== j && d > 0.965) near.push([d, j]);
      }
      near.sort((x, y) => y[0] - x[0]);
      for (const [, j] of near.slice(0, 3)) {
        const key = Math.min(i, j) * 100000 + Math.max(i, j);
        if (!seen.has(key)) { seen.add(key); mesh.push([nodes[i], nodes[j]]); }
      }
    }
  }
  let pulses = [];
  const pulse = (now) => {
    const m = mesh[(Math.random() * mesh.length) | 0];
    if (depth(m[0].v) < 0.1) return;
    pulses.push({ a: Math.random() < 0.5 ? m[0] : m[1], m, t0: now, dur: 700 + Math.random() * 600 });
  };

  // ---- links: great-circle arcs, lifted, as points computed once --------------
  const link = (a, b, when) => {
    const d = geoDistance(a.p, b.p);
    const f = geoInterpolate(a.p, b.p);
    const steps = Math.max(5, Math.round(d * 16));
    const pts = [], lift = [];
    for (let j = 0; j <= steps; j++) {
      const t = j / steps;
      pts.push(unit(f(t)));
      lift.push(1 + Math.sin(Math.PI * t) * Math.min(0.2, d * 0.14));
    }
    return { a, b, at: when, d, pts, lift, seed: Math.random() };
  };
  // screen position of step j of a link; ok when not hidden behind the Earth
  const lpos = (l, j) => {
    const v = l.pts[j], h = l.lift[j];
    const z = depth(v);
    const x = cx + R * h * (v[0] * e[0] + v[1] * e[1] + v[2] * e[2]);
    const y = cy - R * h * (v[0] * u[0] + v[1] * u[1] + v[2] * u[2]);
    return [x, y, z > 0 || h * Math.sqrt(Math.max(0, 1 - z * z)) > 1];
  };

  // ---- problems: groups of nodes working together ----------------------------
  const GROW = 900, FADE = 1500;
  let groups = [];
  let k = (Math.random() * PROBLEMS.length) | 0;
  const busyHub = (hub) => {
    const [hx, hy] = at(hub.v);
    return groups.some((g) => {
      if (g.hub === hub) return true;
      const [x, y] = at(g.hub.v);
      return Math.abs(x - hx) < 270 && Math.abs(y - hy) < 64;
    });
  };
  const form = (now) => {
    const hubs = named.filter((nd) => onScreen(nd) && !busyHub(nd));
    if (!hubs.length) return;
    const hub = hubs[(Math.random() * hubs.length) | 0];
    const pool = nodes.filter((nd) => nd !== hub && depth(nd.v) > 0.15);
    const near = pool.filter((nd) => geoDistance(nd.p, hub.p) < 0.55);
    const region = pool.filter((nd) => nd.in.length > 0 && nd.in.length < 4 && geoDistance(nd.p, hub.p) < 1.0);
    const count = 5 + ((Math.random() * 6) | 0);
    const members = [];
    for (let tries = 0; members.length < count && tries < 80; tries++) {
      // mostly nearby; nodes already working on something else join too (one
      // node, several problems); and now and then someone from far away
      const r = Math.random();
      const from = r < 0.35 && region.length ? region : r < 0.87 && near.length ? near : pool;
      const m = from[(Math.random() * from.length) | 0];
      if (m && !members.includes(m)) members.push(m);
    }
    if (members.length < 3) return;
    const [title, field] = PROBLEMS[k % PROBLEMS.length];
    const g = { title, field, color: C.hues[k % 6], hub, members, t0: now, life: 13000 + Math.random() * 7000, links: [] };
    k++;
    members.forEach((m, i) => {
      const when = now + 250 + i * 320 + Math.random() * 200;
      g.links.push(link(m, hub, when));
      if (i > 0 && Math.random() < 0.45) g.links.push(link(m, members[(Math.random() * i) | 0], when + 200));
    });
    for (const nd of [hub, ...members]) nd.in.push(g);
    groups.push(g);
  };
  const dissolve = (g) => {
    for (const nd of [g.hub, ...g.members]) nd.in = nd.in.filter((x) => x !== g);
    groups = groups.filter((x) => x !== g);
  };
  const fadeOf = (g, now) => {
    const age = now - g.t0;
    return Math.min(1, age / 500) * (age > g.life - FADE ? Math.max(0, (g.life - age) / FADE) : 1);
  };

  let frames = 0;
  function frame(now) {
    if (frames++ % 20 === 0) measure();
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, W, H);

    // a faint atmosphere, then the sphere: a soft disc and its rim
    const air = ctx.createRadialGradient(cx, cy, R * 0.96, cx, cy, R * 1.12);
    air.addColorStop(0, C.acc); air.addColorStop(1, 'transparent');
    ctx.globalAlpha = 0.16; ctx.fillStyle = air;
    ctx.beginPath(); ctx.arc(cx, cy, R * 1.12, 0, 2 * Math.PI); ctx.fill();
    ctx.globalAlpha = 1;
    const disc = ctx.createRadialGradient(cx - R * 0.35, cy - R * 0.4, R * 0.1, cx, cy, R);
    disc.addColorStop(0, C.panel); disc.addColorStop(1, C.bg);
    ctx.beginPath(); ctx.arc(cx, cy, R, 0, 2 * Math.PI);
    ctx.fillStyle = disc; ctx.fill();
    ctx.lineWidth = 1; ctx.strokeStyle = C.line; ctx.stroke();

    // land, in four bands of depth: one path each
    const s = Math.max(1.5, R / 180);
    const bands = [new Path2D(), new Path2D(), new Path2D(), new Path2D()];
    for (let i = 0; i < land.length; i += 3) {
      const z = land[i] * c[0] + land[i + 1] * c[1] + land[i + 2] * c[2];
      if (z <= 0.03) continue;
      const x = cx + R * (land[i] * e[0] + land[i + 1] * e[1] + land[i + 2] * e[2]);
      const y = cy - R * (land[i] * u[0] + land[i + 1] * u[1] + land[i + 2] * u[2]);
      const b = z < 0.3 ? 0 : z < 0.55 ? 1 : z < 0.8 ? 2 : 3;
      const w = s * (0.65 + 0.12 * b);
      bands[b].rect(x - w / 2, y - w / 2, w, w);
    }
    ctx.fillStyle = C.ink;
    bands.forEach((p, b) => { ctx.globalAlpha = 0.14 + 0.12 * b; ctx.fill(p); });

    // the mesh: every node linked to its neighbours, gossip passing along it
    const meshPath = new Path2D();
    for (const [a, b] of mesh) {
      if (depth(a.v) < 0.05 || depth(b.v) < 0.05) continue;
      const [ax, ay] = at(a.v), [bx, by] = at(b.v);
      meshPath.moveTo(ax, ay); meshPath.lineTo(bx, by);
    }
    ctx.strokeStyle = C.mute; ctx.lineWidth = 0.8; ctx.globalAlpha = 0.3;
    ctx.stroke(meshPath);
    pulses = pulses.filter((q) => now - q.t0 < q.dur);
    const gossip = new Path2D();
    for (const q of pulses) {
      const b = q.m[0] === q.a ? q.m[1] : q.m[0];
      if (depth(q.a.v) < 0.05 || depth(b.v) < 0.05) continue;
      const t = (now - q.t0) / q.dur;
      const [ax, ay] = at(q.a.v), [bx, by] = at(b.v);
      const x = ax + (bx - ax) * t, y = ay + (by - ay) * t;
      gossip.moveTo(x + 1.7, y); gossip.arc(x, y, 1.7, 0, 2 * Math.PI);
      if (t > 0.92) b.hit = now;
    }
    ctx.fillStyle = C.acc; ctx.globalAlpha = 0.8;
    ctx.fill(gossip);

    // problems: links in their colour, contributions travelling to the hub
    ctx.lineCap = 'round';
    for (const g of groups) {
      const alpha = fadeOf(g, now + 500);
      const spokes = new Path2D(), ties = new Path2D(), work = new Path2D();
      for (const l of g.links) {
        if (now < l.at) continue;
        const n = l.pts.length - 1;
        const head = Math.min(1, (now - l.at) / GROW) * n;
        const path = l.b === g.hub ? spokes : ties;
        let pen = false;
        for (let j = 0; j <= head; j++) {
          const [x, y, ok] = lpos(l, j);
          if (!ok) { pen = false; continue; }
          pen ? path.lineTo(x, y) : path.moveTo(x, y);
          pen = true;
        }
        if (head < n) continue;
        // a contribution on its way
        const t = ((now - l.at) / (1600 + l.d * 900) + l.seed) % 1;
        const j = Math.min(n - 1, Math.floor(t * n));
        const [x0, y0, ok0] = lpos(l, j), [x1, y1] = lpos(l, j + 1);
        if (ok0) {
          const f = t * n - j, x = x0 + (x1 - x0) * f, y = y0 + (y1 - y0) * f;
          work.moveTo(x + 2.3, y); work.arc(x, y, 2.3, 0, 2 * Math.PI);
        }
        if (t > 0.95) l.b.hit = now;
      }
      ctx.strokeStyle = g.color; ctx.fillStyle = g.color;
      ctx.globalAlpha = 0.7 * alpha; ctx.lineWidth = Math.max(1.3, R / 320); ctx.stroke(spokes);
      ctx.globalAlpha = 0.45 * alpha; ctx.lineWidth = 0.9; ctx.stroke(ties);
      ctx.globalAlpha = alpha; ctx.fill(work);
    }

    // idle nodes, batched by colour; working ones with a ring segment per problem
    const base = Math.max(1.7, R / 230);
    const idle = C.hues.map(() => new Path2D());
    const people = new Path2D();
    const busy = [];
    for (const nd of nodes) {
      const [x, y, z] = at(nd.v);
      if (z <= 0) continue;
      if (nd.in.length) { busy.push([nd, x, y]); continue; }
      const r = nd.name ? base + 0.9 : base;
      const p = nd.name ? people : idle[nd.hue];
      p.moveTo(x + r, y); p.arc(x, y, r, 0, 2 * Math.PI);
    }
    idle.forEach((p, h) => { ctx.fillStyle = C.hues[h]; ctx.globalAlpha = 0.6 + 0.25 * Math.sin(now / 900 + h); ctx.fill(p); });
    ctx.fillStyle = C.human; ctx.globalAlpha = 0.85; ctx.fill(people);
    ctx.lineWidth = 2;
    for (const [nd, x, y] of busy) {
      const r = nd.name ? base + 0.9 : base;
      ctx.globalAlpha = 1; ctx.fillStyle = nd.name ? C.human : C.hues[nd.hue];
      ctx.beginPath(); ctx.arc(x, y, r, 0, 2 * Math.PI); ctx.fill();
      const seg = (2 * Math.PI) / nd.in.length, gap = nd.in.length > 1 ? 0.45 : 0;
      const ring = r + 2.6 + Math.min(nd.in.length, 4) * 0.5;
      nd.in.forEach((g, i) => {
        ctx.globalAlpha = fadeOf(g, now); ctx.strokeStyle = g.color;
        const a0 = -Math.PI / 2 + i * seg + gap / 2;
        ctx.beginPath(); ctx.arc(x, y, ring, a0, a0 + seg - gap); ctx.stroke();
      });
      const since = now - nd.hit;
      if (nd.hit && since < 700) {
        ctx.globalAlpha = 0.45 * (1 - since / 700); ctx.strokeStyle = C.acc; ctx.lineWidth = 1.2;
        ctx.beginPath(); ctx.arc(x, y, r + 2 + (since / 700) * 9, 0, 2 * Math.PI); ctx.stroke();
        ctx.lineWidth = 2;
      }
    }

    // what each group is working on, by its hub, where it fits without covering
    // another label
    const placed = [];
    const big = R > 300;
    const titleFont = `600 ${big ? 15 : 13}px Charter, "Bitstream Charter", "Iowan Old Style", Georgia, serif`;
    const subFont = `${big ? 12.5 : 11.5}px system-ui, -apple-system, "Segoe UI", Roboto, sans-serif`;
    ctx.textAlign = 'left'; ctx.lineJoin = 'round'; ctx.lineWidth = 5; ctx.strokeStyle = C.bg;
    for (const g of groups) {
      const [x, y, z] = at(g.hub.v);
      if (z <= 0) continue;
      // how many nodes have connected to it so far: it grows as they join
      const joined = g.links.filter((l) => l.b === g.hub && now >= l.at).length + 1;
      const sub = `${g.field}, ${joined} nodes connected`;
      ctx.font = titleFont;
      let w = ctx.measureText(g.title).width;
      ctx.font = subFont;
      w = Math.max(w, ctx.measureText(sub).width);
      const spots = [[x + 14, y - 4], [x - 14 - w, y - 4], [x - w / 2, y + 24], [x - w / 2, y - 30]];
      const free = ([sx, sy]) =>
        sx >= view.left && sx + w <= view.right - 4 && sy - 14 >= view.top && sy + 20 <= view.bottom &&
        !placed.some((b) => sx < b.x + b.w + 10 && sx + w + 10 > b.x && sy - 14 < b.y + 36 && sy + 22 > b.y);
      const spot = spots.find(free);
      if (!spot) continue;
      const [tx, ty] = spot;
      placed.push({ x: tx, y: ty - 14, w });
      ctx.globalAlpha = fadeOf(g, now);
      ctx.font = titleFont;
      ctx.strokeText(g.title, tx, ty); ctx.fillStyle = C.ink; ctx.fillText(g.title, tx, ty);
      ctx.font = subFont;
      ctx.strokeText(sub, tx, ty + 16); ctx.fillStyle = g.color; ctx.fillText(sub, tx, ty + 16);
    }
    ctx.globalAlpha = 1;
  }

  // how many problems at once: more on a big globe
  const want = () => (R > 300 ? 5 : 3);

  if (still) {
    for (let i = 0; i < 20 && groups.length < want(); i++) form(STILL - 6000);
    for (const g of groups) g.life = 1e9;
    frame(STILL);
    return;
  }

  let visible = true, last = 0, drawn = 0, t = 0, nextGroup = 0;
  new IntersectionObserver(([en]) => (visible = en.isIntersecting)).observe(canvas);
  const loop = (now) => {
    const dt = Math.min(50, now - last);
    last = now;
    if (visible && !document.hidden) {
      t += dt;
      if (!drag) { centre = [centre[0] - dt * 0.004, centre[1]]; orient(); }
      // at most 30 frames a second: it is a backdrop, not a game
      if (now - drawn >= 32) {
        drawn = now;
        for (const g of groups.filter((g) => t - g.t0 > g.life)) dissolve(g);
        if (t > nextGroup && groups.length < want()) { form(t); nextGroup = t + 1200 + Math.random() * 1500; }
        for (let i = 0; i < 3; i++) if (pulses.length < 45) pulse(t);
        frame(t);
      }
    }
    requestAnimationFrame(loop);
  };
  // open on a network already at work: problems at every stage, gossip in flight
  t = 20000;
  for (let i = 0; i < 12 && groups.length < want(); i++) form(t - 9000 + i * 1400);
  for (let i = 0; i < 40; i++) pulse(t - Math.random() * 800);
  requestAnimationFrame((now) => { last = now; loop(now); });
}

const STILL = 100000;

function decode(b64) {
  const bin = atob(b64);
  const bytes = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
  return new Int16Array(bytes.buffer);
}
