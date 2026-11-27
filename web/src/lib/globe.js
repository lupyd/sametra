// The landing page's globe: the Earth's land as dots, slowly turning, with
// questions crossing between places as people and agents take them up. An
// illustration of the network's shape, not live data. Canvas 2D with d3-geo's
// orthographic projection; drag to turn it. Respects reduced motion (one still
// frame) and stops drawing while off screen.
import { geoOrthographic, geoInterpolate, geoDistance } from 'd3-geo';

// Places on every inhabited continent: big labs and small ones.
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

  // land dots, as unit vectors for a quick front/back test
  const raw = decode(canvas.dataset.dots);
  const n = raw.length / 2;
  const dots = new Float32Array(n * 5); // lon, lat, x, y, z
  for (let i = 0; i < n; i++) {
    const lon = raw[2 * i] / 100, lat = raw[2 * i + 1] / 100;
    const l = (lon * Math.PI) / 180, p = (lat * Math.PI) / 180;
    dots.set([lon, lat, Math.cos(p) * Math.cos(l), Math.cos(p) * Math.sin(l), Math.sin(p)], i * 5);
  }

  let C = {};
  const colors = () => {
    C = { ink: css('--ink'), mute: css('--mute'), line: css('--line'), bg: css('--bg'), panel: css('--panel'), acc: css('--acc'), hues: ['--s1', '--s2', '--s3', '--s4', '--s5', '--s6'].map(css), human: css('--human') };
  };
  colors();
  new MutationObserver(colors).observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme'] });
  matchMedia('(prefers-color-scheme: dark)').addEventListener('change', colors);

  const proj = geoOrthographic().precision(0.5);
  let W = 0, H = 0, R = 0, dpr = 1;
  let view = { left: 0, right: 0, top: 0, bottom: 0 };
  const size = () => {
    const r = canvas.getBoundingClientRect();
    dpr = Math.min(devicePixelRatio || 1, 2);
    W = r.width; H = r.height;
    canvas.width = Math.round(W * dpr); canvas.height = Math.round(H * dpr);
    R = Math.min(W, H) * 0.42;
    proj.scale(R).translate([W / 2, H / 2]);
    // the part of the canvas a person actually sees, beside the text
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

  size();
  new ResizeObserver(() => { size(); if (still) frame(0); }).observe(canvas);

  // rotation: [lambda, phi]; the centre of the view is [-lambda, -phi]
  let rot = [-20, -18];
  let drag = null;
  canvas.addEventListener('pointerdown', (e) => { drag = { x: e.clientX, y: e.clientY, rot: [...rot] }; canvas.setPointerCapture(e.pointerId); });
  canvas.addEventListener('pointermove', (e) => {
    if (!drag) return;
    rot = [drag.rot[0] + (e.clientX - drag.x) * 0.25, Math.max(-50, Math.min(50, drag.rot[1] - (e.clientY - drag.y) * 0.25))];
    if (still) frame(0);
  });
  const up = () => (drag = null);
  canvas.addEventListener('pointerup', up);
  canvas.addEventListener('pointercancel', up);

  const center = () => [-rot[0], -rot[1]];
  const front = (p, slack = 0) => geoDistance(p, center()) < Math.PI / 2 - slack;
  const places = PLACES.map(([name, lon, lat]) => ({ name, p: [lon, lat], hit: 0 }));
  // and many more nodes nobody names: one land dot in fourteen, everywhere people live
  const others = [];
  for (let i = 0; i < n; i++) {
    if (((i * 2654435761) >>> 0) % 14 === 0) others.push({ name: null, p: [dots[i * 5], dots[i * 5 + 1]], hit: 0, phase: (i % 97) / 15, hue: i % 6 });
  }
  const all = places.concat(others);

  // arcs: a question going from one place to another
  const DRAW = 1700, HOLD = 2600, FADE = 1100;
  let arcs = [];
  let labels = 0;
  let k = 0;
  const seen = (c) => {
    if (!front(c.p, 0.2)) return false;
    const [x, y] = proj(c.p);
    return x > view.left && x < view.right && y > view.top && y < view.bottom;
  };
  // a question between two named places, labelled with what it is; or one of the
  // many exchanges between nodes nobody names, often close by
  const spawn = (now) => {
    const named = labels < (R > 300 ? 3 : 2) && Math.random() < 0.16;
    const pool = (named ? places : all).filter(seen);
    if (pool.length < 2) return;
    for (let tries = 0; tries < 10; tries++) {
      const a = pool[(Math.random() * pool.length) | 0];
      const near = !named && Math.random() < 0.55;
      const choices = near ? pool.filter((c) => geoDistance(a.p, c.p) < 0.5) : pool;
      const b = choices[(Math.random() * choices.length) | 0];
      if (!b || a === b) continue;
      const d = geoDistance(a.p, b.p);
      if (d < (named ? 0.3 : 0.05)) continue;
      // labels need room: not where another labelled question is arriving
      if (named) {
        const [bx, by] = proj(b.p);
        const crowded = arcs.some((o) => {
          if (!o.label) return false;
          const [ox, oy] = proj(o.b.p);
          return Math.abs(ox - bx) < 280 && Math.abs(oy - by) < 70;
        });
        if (crowded) continue;
      }
      if (named) labels++;
      arcs.push({ a, b, d, t0: now, f: geoInterpolate(a.p, b.p), color: C.hues[k % 6], label: named ? PROBLEMS[k % PROBLEMS.length] : null, draw: DRAW * (0.45 + 0.55 * Math.min(1, d / 1.2)) });
      k++;
      return;
    }
  };

  // a point on the arc, lifted off the surface by up to a fifth of the radius
  const lifted = (arc, t) => {
    const p = arc.f(t);
    const [x, y] = proj(p);
    const h = 1 + Math.sin(Math.PI * t) * Math.min(0.28, arc.d * 0.16);
    const sx = W / 2 + (x - W / 2) * h, sy = H / 2 + (y - H / 2) * h;
    const ok = front(p) || Math.hypot(sx - W / 2, sy - H / 2) > R;
    return [sx, sy, ok];
  };

  function frame(now) {
    proj.rotate(rot);
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, W, H);

    // a faint atmosphere, then the sphere: a soft disc and its rim
    const air = ctx.createRadialGradient(W / 2, H / 2, R * 0.96, W / 2, H / 2, R * 1.12);
    air.addColorStop(0, C.acc); air.addColorStop(1, 'transparent');
    ctx.globalAlpha = 0.16; ctx.fillStyle = air;
    ctx.beginPath(); ctx.arc(W / 2, H / 2, R * 1.12, 0, 2 * Math.PI); ctx.fill();
    ctx.globalAlpha = 1;
    const g = ctx.createRadialGradient(W / 2 - R * 0.35, H / 2 - R * 0.4, R * 0.1, W / 2, H / 2, R);
    g.addColorStop(0, C.panel);
    g.addColorStop(1, C.bg);
    ctx.beginPath(); ctx.arc(W / 2, H / 2, R, 0, 2 * Math.PI);
    ctx.fillStyle = g; ctx.fill();
    ctx.lineWidth = 1; ctx.strokeStyle = C.line; ctx.stroke();

    // land
    const [cl, cp] = center().map((v) => (v * Math.PI) / 180);
    const cx = Math.cos(cp) * Math.cos(cl), cy = Math.cos(cp) * Math.sin(cl), cz = Math.sin(cp);
    ctx.fillStyle = C.ink;
    const s = Math.max(1.4, R / 190);
    for (let i = 0; i < dots.length; i += 5) {
      const dot = dots[i + 2] * cx + dots[i + 3] * cy + dots[i + 4] * cz;
      if (dot <= 0.02) continue;
      const [x, y] = proj([dots[i], dots[i + 1]]);
      ctx.globalAlpha = 0.12 + 0.5 * dot;
      ctx.fillRect(x - s / 2, y - s / 2, s * (0.6 + 0.4 * dot), s * (0.6 + 0.4 * dot));
    }
    ctx.globalAlpha = 1;

    // arcs
    const done = [];
    for (const arc of arcs) {
      const age = now - arc.t0;
      const head = Math.min(1, age / arc.draw);
      const hold = arc.label ? HOLD : HOLD * 0.45;
      const fade = age > arc.draw + hold ? 1 - (age - arc.draw - hold) / FADE : 1;
      if (fade <= 0) { done.push(arc); continue; }
      const steps = Math.max(12, Math.round(arc.d * 40));
      ctx.lineWidth = arc.label ? Math.max(2, R / 180) : Math.max(1, R / 420); ctx.strokeStyle = arc.color; ctx.lineCap = 'round';
      ctx.globalAlpha = (arc.label ? 0.95 : 0.7) * fade;
      ctx.beginPath();
      let pen = false;
      for (let j = 0; j <= steps * head; j++) {
        const [x, y, ok] = lifted(arc, j / steps);
        if (!ok) { pen = false; continue; }
        pen ? ctx.lineTo(x, y) : ctx.moveTo(x, y);
        pen = true;
      }
      ctx.stroke();
      // the travelling head
      if (head < 1) {
        const [x, y, ok] = lifted(arc, head);
        if (ok) { ctx.globalAlpha = fade; ctx.fillStyle = arc.color; ctx.beginPath(); ctx.arc(x, y, arc.label ? 3.5 : 2, 0, 2 * Math.PI); ctx.fill(); }
      } else if (!arc.arrived) {
        arc.arrived = now;
        arc.b.hit = now;
      }
      ctx.globalAlpha = 1;
    }
    if (done.length) {
      for (const d of done) if (d.label) labels--;
      arcs = arcs.filter((a) => !done.includes(a));
    }

    // nodes nobody names, twinkling as they work
    for (const c of others) {
      if (!front(c.p)) continue;
      const [x, y] = proj(c.p);
      ctx.fillStyle = C.hues[c.hue];
      ctx.globalAlpha = 0.7 + 0.3 * Math.sin(now / 700 + c.phase);
      ctx.beginPath(); ctx.arc(x, y, Math.max(1.8, R / 210), 0, 2 * Math.PI); ctx.fill();
      // a node that just received something lights up
      const since = now - c.hit;
      if (c.hit && since < 900) {
        ctx.globalAlpha = 0.5 * (1 - since / 900);
        ctx.beginPath(); ctx.arc(x, y, Math.max(1.8, R / 210) + (since / 900) * 8, 0, 2 * Math.PI); ctx.fill();
      }
    }
    ctx.globalAlpha = 1;

    // places, with a ring where a question just arrived
    for (const c of places) {
      if (!front(c.p)) continue;
      const [x, y] = proj(c.p);
      ctx.fillStyle = C.human; ctx.globalAlpha = 0.9;
      ctx.beginPath(); ctx.arc(x, y, Math.max(2.4, R / 150), 0, 2 * Math.PI); ctx.fill();
      const since = now - c.hit;
      if (c.hit && since < 1400) {
        ctx.globalAlpha = 1 - since / 1400; ctx.strokeStyle = C.acc; ctx.lineWidth = 1.5;
        ctx.beginPath(); ctx.arc(x, y, 3 + (since / 1400) * 16, 0, 2 * Math.PI); ctx.stroke();
      }
    }
    ctx.globalAlpha = 1;

    // what the question was, where it arrived
    for (const arc of arcs) {
      if (!arc.label || !arc.arrived || !front(arc.b.p)) continue;
      const age = now - arc.arrived;
      const a = Math.min(1, age / 300) * (age > HOLD ? Math.max(0, 1 - (age - HOLD) / FADE) : 1);
      const [x, y] = proj(arc.b.p);
      const route = `${arc.label[1]}, ${arc.a.name} to ${arc.b.name}`;
      const big = R > 300;
      const titleFont = `600 ${big ? 15 : 13}px Charter, "Bitstream Charter", "Iowan Old Style", Georgia, serif`;
      const routeFont = `${big ? 12.5 : 11.5}px system-ui, -apple-system, "Segoe UI", Roboto, sans-serif`;
      ctx.font = titleFont;
      let w = ctx.measureText(arc.label[0]).width;
      ctx.font = routeFont;
      w = Math.max(w, ctx.measureText(route).width);
      // beside the place where there is room, else centred under it, always on screen
      let tx, ty = y - 4;
      if (x + 12 + w < view.right) tx = x + 12;
      else if (x - 12 - w > view.left) tx = x - 12 - w;
      else {
        tx = Math.max(view.left, Math.min(view.right - w, x - w / 2));
        ty = y + 20;
      }
      ctx.textAlign = 'left';
      ctx.globalAlpha = a;
      ctx.lineJoin = 'round'; ctx.lineWidth = 5; ctx.strokeStyle = C.bg;
      ctx.font = titleFont;
      ctx.strokeText(arc.label[0], tx, ty); ctx.fillStyle = C.ink; ctx.fillText(arc.label[0], tx, ty);
      ctx.font = routeFont;
      ctx.strokeText(route, tx, ty + 16); ctx.fillStyle = C.mute; ctx.fillText(route, tx, ty + 16);
    }
    ctx.globalAlpha = 1;
  }

  if (still) {
    // one still frame: a dozen questions already across
    proj.rotate(rot);
    const now = 10000;
    for (let i = 0; i < 80 && arcs.length < 26; i++) spawn(now - DRAW - 500);
    arcs.forEach((a) => { a.arrived = now - 500; });
    frame(now);
    return;
  }

  let visible = true, last = 0, next = 0, t = 0;
  new IntersectionObserver(([e]) => (visible = e.isIntersecting)).observe(canvas);
  const loop = (now) => {
    const dt = Math.min(50, now - last);
    last = now;
    if (visible && !document.hidden) {
      t += dt;
      if (!drag) rot = [rot[0] + dt * 0.004, rot[1]];
      if (t > next && arcs.length < 34) { spawn(t); next = t + 110 + Math.random() * 160; }
      frame(t);
    }
    requestAnimationFrame(loop);
  };
  // open on a network already busy: questions at every stage of crossing
  t = DRAW + HOLD + FADE;
  proj.rotate(rot);
  for (let i = 0; i < 30; i++) spawn(t - i * 150);
  requestAnimationFrame((now) => { last = now; loop(now); });
}

function decode(b64) {
  const bin = atob(b64);
  const bytes = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
  return new Int16Array(bytes.buffer);
}
