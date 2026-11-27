// The landing page's globe: a scripted film, replayed. Everything (the nodes,
// the mesh between them, which groups form where and when, who joins them) is
// decided at build time (earth.js); this only draws it.
//
// Two canvases. The base, drawn once (and again only on resize, theme change or
// drag): the Earth, its land as dots, every node and the mesh. The overlay,
// redrawn at most 24 times a second with very little on it: the groups at work
// (links growing in their colour, contributions moving to the hub, a ring
// segment per group on each working node, a label) and gossip pulses on the mesh.
// Screen positions are computed once per view, not per frame.
//
// A demo of how work moves across the network, not live data.
import { geoInterpolate } from 'd3-geo';

const css = (name) => getComputedStyle(document.documentElement).getPropertyValue(name).trim();
const rad = Math.PI / 180;
const unit = ([lon, lat]) => [Math.cos(lat * rad) * Math.cos(lon * rad), Math.cos(lat * rad) * Math.sin(lon * rad), Math.sin(lat * rad)];
const GROW = 900, FADE = 1500, FPS = 20;

export function globe(base, { avoid, clip } = {}) {
  const S = JSON.parse(base.dataset.scene);
  const still = matchMedia('(prefers-reduced-motion: reduce)').matches;
  const over = document.createElement('canvas');
  over.setAttribute('aria-hidden', 'true');
  over.className = 'over';
  base.after(over);
  const bctx = base.getContext('2d'), ctx = over.getContext('2d');

  // ---- the scene ----------------------------------------------------------------
  const raw = decode(S.land);
  const land = new Float32Array((raw.length / 2) * 3);
  for (let i = 0; i < raw.length / 2; i++) land.set(unit([raw[2 * i] / 100, raw[2 * i + 1] / 100]), i * 3);
  const nodes = [];
  for (let i = 0; i < S.nodes.length; i += 4) nodes.push({ p: [S.nodes[i], S.nodes[i + 1]], v: unit([S.nodes[i], S.nodes[i + 1]]), hue: S.nodes[i + 2], named: S.nodes[i + 3] === 1 });
  // links of each group, as points along the great circle (computed once)
  const arc = (a, b, at) => {
    const d = Math.acos(Math.max(-1, Math.min(1, a.v[0] * b.v[0] + a.v[1] * b.v[1] + a.v[2] * b.v[2])));
    const f = geoInterpolate(a.p, b.p);
    const steps = Math.max(4, Math.round(d * 14));
    const pts = [];
    for (let j = 0; j <= steps; j++) pts.push([unit(f(j / steps)), 1 + Math.sin((Math.PI * j) / steps) * Math.min(0.2, d * 0.14)]);
    return { a, b, at, d, pts, xy: null, seed: Math.abs(a.p[0] * 13.7 + b.p[1] * 7.3) % 1 };
  };
  const groups = S.groups.map((g) => {
    const hub = nodes[g.hub];
    const links = g.m.map((i, k) => arc(nodes[i], hub, 250 + k * 320));
    for (const [x, y] of g.ties) links.push(arc(nodes[x], nodes[y], 250 + g.m.indexOf(x) * 320 + 200));
    return { ...g, hub, members: g.m.map((i) => nodes[i]), links };
  });
  const mesh = [];
  for (let i = 0; i < S.mesh.length; i += 2) mesh.push([nodes[S.mesh[i]], nodes[S.mesh[i + 1]]]);

  // ---- view ---------------------------------------------------------------------
  let C = {};
  let W = 0, H = 0, R = 0, cx = 0, cy = 0, bdpr = 1, odpr = 1;
  let view = { left: 0, right: 0, top: 0, bottom: 0 };
  let centre = [...S.view];
  let c, e, u;
  const orient = () => {
    c = unit(centre);
    const l = centre[0] * rad, p = centre[1] * rad;
    e = [-Math.sin(l), Math.cos(l), 0];
    u = [-Math.sin(p) * Math.cos(l), -Math.sin(p) * Math.sin(l), Math.cos(p)];
  };
  // screen x, y (lifted by h) and depth of a unit vector
  const at = (v, h = 1) => [cx + R * h * (v[0] * e[0] + v[1] * e[1] + v[2] * e[2]), cy - R * h * (v[0] * u[0] + v[1] * u[1] + v[2] * u[2]), v[0] * c[0] + v[1] * c[1] + v[2] * c[2]];

  const measure = () => {
    const r = base.getBoundingClientRect();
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

  // everything on screen, once per view: node positions, link polylines, labels
  const project = () => {
    for (const n of nodes) [n.x, n.y, n.z] = at(n.v);
    for (const g of groups) {
      for (const l of g.links) {
        l.xy = l.pts.map(([v, h]) => {
          const [x, y, z] = at(v, h);
          return [x, y, z > 0 || h * Math.sqrt(Math.max(0, 1 - z * z)) > 1];
        });
      }
    }
    placeLabels();
  };

  // labels: beside the hub where there is room, kept clear of the labels of
  // groups on screen at the same time; a group with no room goes unlabelled
  const big = () => R > 300;
  const fonts = () => [`600 ${big() ? 15 : 13}px Charter, "Bitstream Charter", "Iowan Old Style", Georgia, serif`, `${big() ? 12.5 : 11.5}px system-ui, -apple-system, "Segoe UI", Roboto, sans-serif`];
  const placeLabels = () => {
    const [tf, sf] = fonts();
    const placed = [];
    for (const g of groups) {
      g.label = null;
      const { x, y, z } = g.hub;
      if (z <= 0.1) continue;
      ctx.font = tf;
      let w = ctx.measureText(g.t).width;
      ctx.font = sf;
      w = Math.max(w, ctx.measureText(`${g.f}, 00 nodes connected`).width);
      const spots = [[x + 14, y - 4], [x - 14 - w, y - 4], [x - w / 2, y + 24], [x - w / 2, y - 30]];
      const free = ([sx, sy]) =>
        sx >= view.left && sx + w <= view.right - 4 && sy - 14 >= view.top && sy + 20 <= view.bottom &&
        !placed.some((b) => overlapsInTime(b.g, g) && sx < b.x + b.w + 10 && sx + w + 10 > b.x && sy - 14 < b.y + 36 && sy + 22 > b.y);
      const spot = spots.find(free);
      if (!spot) continue;
      g.label = spot;
      placed.push({ g, x: spot[0], y: spot[1] - 14, w });
    }
  };
  const overlapsInTime = (a, b) => {
    const d = Math.abs(a.s - b.s);
    return Math.min(d, S.period - d) < Math.max(a.d, b.d);
  };

  const size = () => {
    const r = base.getBoundingClientRect();
    W = r.width; H = r.height;
    bdpr = Math.min(devicePixelRatio || 1, 1.5);
    odpr = 1;
    base.width = Math.round(W * bdpr); base.height = Math.round(H * bdpr);
    R = Math.min(W, H) * 0.42;
    cx = W / 2; cy = H / 2;
    measure();
    fitOver();
  };
  // the overlay covers only what can be seen of the globe (beside the text,
  // inside the hero, on the sphere), so there is less to paint each frame
  let ox = 0, oy = 0;
  const fitOver = () => {
    const left = Math.max(view.left, cx - R * 1.25), right = Math.min(view.right + 12, cx + R * 1.25);
    const top = Math.max(view.top - 12, cy - R * 1.25), bottom = Math.min(view.bottom + 12, cy + R * 1.25);
    ox = Math.floor(left); oy = Math.floor(top);
    const w = Math.max(1, Math.ceil(right - ox)), h = Math.max(1, Math.ceil(bottom - oy));
    Object.assign(over.style, { left: ox + 'px', top: oy + 'px', width: w + 'px', height: h + 'px' });
    over.width = Math.round(w * odpr); over.height = Math.round(h * odpr);
  };

  // ---- the base: drawn rarely -----------------------------------------------------
  const drawBase = () => {
    const b = bctx;
    b.setTransform(bdpr, 0, 0, bdpr, 0, 0);
    b.clearRect(0, 0, W, H);
    const air = b.createRadialGradient(cx, cy, R * 0.96, cx, cy, R * 1.12);
    air.addColorStop(0, C.acc); air.addColorStop(1, 'transparent');
    b.globalAlpha = 0.16; b.fillStyle = air;
    b.beginPath(); b.arc(cx, cy, R * 1.12, 0, 2 * Math.PI); b.fill();
    b.globalAlpha = 1;
    const disc = b.createRadialGradient(cx - R * 0.35, cy - R * 0.4, R * 0.1, cx, cy, R);
    disc.addColorStop(0, C.panel); disc.addColorStop(1, C.bg);
    b.beginPath(); b.arc(cx, cy, R, 0, 2 * Math.PI);
    b.fillStyle = disc; b.fill();
    b.lineWidth = 1; b.strokeStyle = C.line; b.stroke();
    // land in four bands of depth
    const s = Math.max(1.5, R / 180);
    const bands = [new Path2D(), new Path2D(), new Path2D(), new Path2D()];
    for (let i = 0; i < land.length; i += 3) {
      const v = [land[i], land[i + 1], land[i + 2]];
      const [x, y, z] = at(v);
      if (z <= 0.03) continue;
      const k = z < 0.3 ? 0 : z < 0.55 ? 1 : z < 0.8 ? 2 : 3;
      const w = s * (0.65 + 0.12 * k);
      bands[k].rect(x - w / 2, y - w / 2, w, w);
    }
    b.fillStyle = C.ink;
    bands.forEach((p, k) => { b.globalAlpha = 0.14 + 0.12 * k; b.fill(p); });
    // the mesh
    const m = new Path2D();
    for (const [p, q] of mesh) {
      if (p.z < 0.05 || q.z < 0.05) continue;
      m.moveTo(p.x, p.y); m.lineTo(q.x, q.y);
    }
    b.strokeStyle = C.mute; b.lineWidth = 0.8; b.globalAlpha = 0.3; b.stroke(m);
    // nodes, by colour
    const r0 = Math.max(1.7, R / 230);
    const byHue = C.hues.map(() => new Path2D()), named = new Path2D();
    for (const n of nodes) {
      if (n.z <= 0) continue;
      const r = n.named ? r0 + 0.9 : r0;
      const p = n.named ? named : byHue[n.hue];
      p.moveTo(n.x + r, n.y); p.arc(n.x, n.y, r, 0, 2 * Math.PI);
    }
    byHue.forEach((p, h) => { b.fillStyle = C.hues[h]; b.globalAlpha = 0.75; b.fill(p); });
    b.fillStyle = C.human; b.globalAlpha = 0.85; b.fill(named);
    b.globalAlpha = 1;
  };

  // ---- the overlay: a little, often ------------------------------------------------
  const PULSES = 28;
  const drawOver = (T) => {
    ctx.setTransform(odpr, 0, 0, odpr, -ox * odpr, -oy * odpr);
    ctx.clearRect(ox, oy, over.width / odpr, over.height / odpr);
    const tau = T % S.period;

    // gossip on the mesh: each pulse walks a fixed sequence of edges
    const gossip = new Path2D();
    for (let j = 0; j < PULSES; j++) {
      const dur = 900 + (j % 5) * 120;
      const k = Math.floor((T + j * 337) / dur);
      const t = ((T + j * 337) % dur) / dur;
      const [p, q] = mesh[(k * 7919 + j * 104729) % mesh.length];
      if (p.z < 0.05 || q.z < 0.05) continue;
      const x = p.x + (q.x - p.x) * t, y = p.y + (q.y - p.y) * t;
      gossip.moveTo(x + 1.7, y); gossip.arc(x, y, 1.7, 0, 2 * Math.PI);
    }
    ctx.fillStyle = C.acc; ctx.globalAlpha = 0.75; ctx.fill(gossip);

    // groups at work
    const busy = new Map();
    const [tf, sf] = fonts();
    ctx.lineCap = 'round';
    for (const g of groups) {
      const age = (tau - g.s + S.period) % S.period;
      if (age >= g.d) continue;
      const alpha = Math.min(1, age / 500) * (age > g.d - FADE ? Math.max(0, (g.d - age) / FADE) : 1);
      const color = C.hues[g.h];
      const spokes = new Path2D(), ties = new Path2D(), work = new Path2D();
      let joined = 1;
      for (const l of g.links) {
        const since = age - l.at;
        if (since < 0) continue;
        const n = l.xy.length - 1;
        const head = Math.min(1, since / GROW) * n;
        const path = l.b === g.hub ? spokes : ties;
        let pen = false;
        for (let j = 0; j <= head; j++) {
          const [x, y, ok] = l.xy[j];
          if (!ok) { pen = false; continue; }
          pen ? path.lineTo(x, y) : path.moveTo(x, y);
          pen = true;
        }
        if (head < n) continue;
        if (l.b === g.hub) joined++;
        for (const nd of [l.a, l.b]) { if (!busy.has(nd)) busy.set(nd, []); if (!busy.get(nd).includes(g)) busy.get(nd).push(g); }
        // a contribution on its way
        const t = (since / (1600 + l.d * 900) + l.seed) % 1;
        const j = Math.min(n - 1, Math.floor(t * n)), f = t * n - j;
        const [x0, y0, ok] = l.xy[j], [x1, y1] = l.xy[j + 1];
        if (ok) { const x = x0 + (x1 - x0) * f, y = y0 + (y1 - y0) * f; work.moveTo(x + 2.3, y); work.arc(x, y, 2.3, 0, 2 * Math.PI); }
      }
      ctx.strokeStyle = color; ctx.fillStyle = color;
      ctx.globalAlpha = 0.7 * alpha; ctx.lineWidth = Math.max(1.3, R / 320); ctx.stroke(spokes);
      ctx.globalAlpha = 0.45 * alpha; ctx.lineWidth = 0.9; ctx.stroke(ties);
      ctx.globalAlpha = alpha; ctx.fill(work);
      g.now = { alpha, joined, color };
    }

    // working nodes: a ring with a segment for each group
    const r0 = Math.max(1.7, R / 230);
    ctx.lineWidth = 2;
    for (const [nd, gs] of busy) {
      if (nd.z <= 0) continue;
      const r = nd.named ? r0 + 0.9 : r0;
      ctx.globalAlpha = 1; ctx.fillStyle = nd.named ? C.human : C.hues[nd.hue];
      ctx.beginPath(); ctx.arc(nd.x, nd.y, r, 0, 2 * Math.PI); ctx.fill();
      const seg = (2 * Math.PI) / gs.length, gap = gs.length > 1 ? 0.45 : 0;
      const ring = r + 2.6 + Math.min(gs.length, 4) * 0.5;
      gs.forEach((g, i) => {
        ctx.globalAlpha = g.now.alpha; ctx.strokeStyle = g.now.color;
        const a0 = -Math.PI / 2 + i * seg + gap / 2;
        ctx.beginPath(); ctx.arc(nd.x, nd.y, ring, a0, a0 + seg - gap); ctx.stroke();
      });
    }

    // labels: what each group works on, and how many nodes have connected so far
    ctx.textAlign = 'left'; ctx.lineJoin = 'round'; ctx.lineWidth = 5; ctx.strokeStyle = C.bg;
    for (const g of groups) {
      const age = (tau - g.s + S.period) % S.period;
      if (age >= g.d || !g.label) continue;
      const [tx, ty] = g.label;
      ctx.globalAlpha = g.now.alpha;
      ctx.font = tf;
      ctx.strokeText(g.t, tx, ty); ctx.fillStyle = C.ink; ctx.fillText(g.t, tx, ty);
      ctx.font = sf;
      const sub = `${g.f}, ${g.now.joined} nodes connected`;
      ctx.strokeText(sub, tx, ty + 16); ctx.fillStyle = g.now.color; ctx.fillText(sub, tx, ty + 16);
    }
    ctx.globalAlpha = 1;
  };

  // ---- run --------------------------------------------------------------------------
  const colors = () => {
    C = { ink: css('--ink'), mute: css('--mute'), line: css('--line'), bg: css('--bg'), panel: css('--panel'), acc: css('--acc'), hues: ['--s1', '--s2', '--s3', '--s4', '--s5', '--s6'].map(css), human: css('--human') };
  };
  // open mid-film, with groups already at work
  let T = S.period * 0.37;
  const redraw = () => { orient(); size(); project(); drawBase(); drawOver(T); };
  colors();
  redraw();
  const recolor = () => { colors(); drawBase(); drawOver(T); };
  new MutationObserver(recolor).observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme'] });
  matchMedia('(prefers-color-scheme: dark)').addEventListener('change', recolor);
  new ResizeObserver(() => redraw()).observe(base);
  // layout may shift as fonts load: re-measure a moment later
  setTimeout(() => { measure(); fitOver(); placeLabels(); drawOver(T); }, 800);

  // drag to turn: redraw the base at most once a frame while dragging
  let drag = null, pending = false;
  base.addEventListener('pointerdown', (ev) => { drag = { x: ev.clientX, y: ev.clientY, centre: [...centre] }; base.setPointerCapture(ev.pointerId); });
  base.addEventListener('pointermove', (ev) => {
    if (!drag) return;
    centre = [drag.centre[0] - (ev.clientX - drag.x) * 0.25, Math.max(-50, Math.min(50, drag.centre[1] + (ev.clientY - drag.y) * 0.25))];
    if (!pending) {
      pending = true;
      requestAnimationFrame(() => { pending = false; orient(); project(); drawBase(); drawOver(T); });
    }
  });
  const up = () => (drag = null);
  base.addEventListener('pointerup', up);
  base.addEventListener('pointercancel', up);

  if (still) return;
  let visible = true, last = 0, drawn = 0;
  new IntersectionObserver(([en]) => (visible = en.isIntersecting)).observe(base);
  const loop = (now) => {
    const dt = Math.min(100, now - last);
    last = now;
    if (visible && !document.hidden) {
      T += dt;
      if (now - drawn >= 1000 / FPS) { drawn = now; drawOver(T); }
    }
    requestAnimationFrame(loop);
  };
  requestAnimationFrame((now) => { last = now; loop(now); });
}

function decode(b64) {
  const bin = atob(b64);
  const bytes = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
  return new Int16Array(bytes.buffer);
}
