// The landing page's globe: a scripted film, replayed. Everything (the land, the
// nodes, the mesh between them, which groups form where and when, who joins
// them, the arc of every link) is decided at build time (earth.js). The film is
// one turn of the globe long, so its hubs face the viewer while they work.
//
// What is left for the browser is the final rendering: each frame rotates the
// precomputed points (a few multiply-adds each, no trigonometry, no allocation)
// and draws them in a handful of batched paths, at full resolution. The sphere
// itself is painted once per size and theme and copied in, and the canvas covers
// only the part of the globe that can be seen (the hero clips the rest).
//
// A demo of how work moves across the network, not live data.

const css = (name) => getComputedStyle(document.documentElement).getPropertyValue(name).trim();
const rad = Math.PI / 180;
const GROW = 900, FADE = 1500, FPS = 30, PULSES = 28;

// lon/lat (hundredths of a degree, int16 pairs) -> unit vectors, once
function units(b64) {
  const bin = atob(b64);
  const bytes = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
  const ll = new Int16Array(bytes.buffer);
  const v = new Float32Array((ll.length / 2) * 3);
  for (let i = 0, k = 0; i < ll.length; i += 2, k += 3) {
    const lon = (ll[i] / 100) * rad, lat = (ll[i + 1] / 100) * rad;
    v[k] = Math.cos(lat) * Math.cos(lon); v[k + 1] = Math.cos(lat) * Math.sin(lon); v[k + 2] = Math.sin(lat);
  }
  return v;
}

export function globe(canvas, { avoid, clip } = {}) {
  const S = JSON.parse(canvas.dataset.scene);
  const box = canvas.parentElement; // the globe's full square; the canvas is the visible part of it
  const still = matchMedia('(prefers-reduced-motion: reduce)').matches;
  const ctx = canvas.getContext('2d');

  // ---- the scene, unpacked once ---------------------------------------------------
  const land = units(S.land), arcV = units(S.arcs);
  const N = S.nodes.length / 4;
  const nv = new Float32Array(N * 3), hue = new Uint8Array(N), named = new Uint8Array(N);
  for (let i = 0; i < N; i++) {
    const lon = S.nodes[4 * i] * rad, lat = S.nodes[4 * i + 1] * rad;
    nv[3 * i] = Math.cos(lat) * Math.cos(lon); nv[3 * i + 1] = Math.cos(lat) * Math.sin(lon); nv[3 * i + 2] = Math.sin(lat);
    hue[i] = S.nodes[4 * i + 2]; named[i] = S.nodes[4 * i + 3];
  }
  // screen positions of nodes this frame
  const nx = new Float32Array(N), ny = new Float32Array(N), nz = new Float32Array(N);
  const groups = S.groups.map((g) => ({
    ...g,
    links: g.links.map(([a, b, at, off, n]) => {
      const d = Math.acos(Math.max(-1, Math.min(1, nv[3 * a] * nv[3 * b] + nv[3 * a + 1] * nv[3 * b + 1] + nv[3 * a + 2] * nv[3 * b + 2])));
      // arcs lift off the surface towards their middle
      const lift = new Float32Array(n);
      for (let j = 0; j < n; j++) lift[j] = 1 + Math.sin((Math.PI * j) / (n - 1)) * Math.min(0.2, d * 0.14);
      return { a, b, at, off, n, d, lift, seed: (a * 0.618 + b * 0.414) % 1, xs: new Float32Array(n), ys: new Float32Array(n), ok: new Uint8Array(n) };
    }),
    spot: -1,
  }));

  // ---- view -----------------------------------------------------------------------
  let C = {};
  let W = 0, H = 0, R = 0, cx = 0, cy = 0, dpr = 1, ox = 0, oy = 0;
  let view = { left: 0, right: 0, top: 0, bottom: 0 };
  // where the user has turned it, on top of the film's own turn
  let turn = 0, tilt = 0;
  let c0 = 0, c1 = 0, c2 = 0, e0 = 0, e1 = 0, u0 = 0, u1 = 0, u2 = 0;
  const orient = (T) => {
    const lon = (S.view[0] - (360 * (T % S.period)) / S.period + turn) * rad;
    const lat = Math.max(-50, Math.min(50, S.view[1] + tilt)) * rad;
    const cl = Math.cos(lon), sl = Math.sin(lon), cp = Math.cos(lat), sp = Math.sin(lat);
    c0 = cp * cl; c1 = cp * sl; c2 = sp;
    e0 = -sl; e1 = cl;
    u0 = -sp * cl; u1 = -sp * sl; u2 = cp;
  };

  const measure = () => {
    const r = box.getBoundingClientRect();
    const bounds = clip ? clip.getBoundingClientRect() : { left: 0, right: innerWidth, top: r.top, bottom: r.bottom };
    const side = avoid && avoid.getBoundingClientRect();
    const overlaps = side && side.right > r.left && side.bottom > r.top && side.top < r.bottom;
    view = {
      left: Math.max(0, Math.max(bounds.left, 0) - r.left, overlaps ? side.right + 24 - r.left : 0),
      right: Math.min(W, Math.min(bounds.right, innerWidth) - r.left - 12),
      top: Math.max(0, bounds.top - r.top + 12),
      bottom: Math.min(H, bounds.bottom - r.top - 12),
    };
    // the canvas: what is on screen of the globe and its glow, nothing more
    const left = Math.max(0, Math.max(bounds.left, 0) - r.left, cx - R * 1.13), right = Math.min(W, Math.min(bounds.right, innerWidth) - r.left, cx + R * 1.13);
    const top = Math.max(0, bounds.top - r.top, cy - R * 1.13), bottom = Math.min(H, bounds.bottom - r.top, cy + R * 1.13);
    ox = Math.floor(left); oy = Math.floor(top);
    const w = Math.max(1, Math.ceil(right) - ox), h = Math.max(1, Math.ceil(bottom) - oy);
    Object.assign(canvas.style, { left: ox + 'px', top: oy + 'px', width: w + 'px', height: h + 'px' });
    canvas.width = Math.round(w * dpr); canvas.height = Math.round(h * dpr);
    paintSphere();
  };

  // the sphere (atmosphere, disc, rim): painted once per size and theme
  const sphere = document.createElement('canvas');
  const paintSphere = () => {
    sphere.width = canvas.width; sphere.height = canvas.height;
    const b = sphere.getContext('2d');
    b.setTransform(dpr, 0, 0, dpr, -ox * dpr, -oy * dpr);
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
  };

  // labels: text widths measured once per size
  const big = () => R > 300;
  let tf = '', sf = '';
  const fonts = () => {
    tf = `600 ${big() ? 15 : 13}px Charter, "Bitstream Charter", "Iowan Old Style", Georgia, serif`;
    sf = `${big() ? 12.5 : 11.5}px system-ui, -apple-system, "Segoe UI", Roboto, sans-serif`;
    for (const g of groups) {
      ctx.font = tf;
      const w = ctx.measureText(g.t).width;
      ctx.font = sf;
      g.w = Math.max(w, ctx.measureText(`${g.f}, 00 nodes connected`).width);
      g.spot = -1;
    }
  };

  const size = () => {
    const r = box.getBoundingClientRect();
    W = r.width; H = r.height;
    dpr = Math.min(devicePixelRatio || 1, 2);
    R = Math.min(W, H) * 0.42;
    cx = W / 2; cy = H / 2;
    measure();
    fonts();
  };

  // ---- one frame -------------------------------------------------------------------
  const bands = [null, null, null, null];
  const draw = (T) => {
    orient(T);
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.clearRect(0, 0, canvas.width, canvas.height);
    ctx.drawImage(sphere, 0, 0);
    ctx.setTransform(dpr, 0, 0, dpr, -ox * dpr, -oy * dpr);

    // land in four bands of depth
    const s = Math.max(1.5, R / 180);
    for (let k = 0; k < 4; k++) bands[k] = new Path2D();
    for (let i = 0; i < land.length; i += 3) {
      const x = land[i], y = land[i + 1], z = land[i + 2];
      const d = x * c0 + y * c1 + z * c2;
      if (d <= 0.03) continue;
      const k = d < 0.3 ? 0 : d < 0.55 ? 1 : d < 0.8 ? 2 : 3;
      const w = s * (0.65 + 0.12 * k);
      bands[k].rect(cx + R * (x * e0 + y * e1) - w / 2, cy - R * (x * u0 + y * u1 + z * u2) - w / 2, w, w);
    }
    ctx.fillStyle = C.ink;
    for (let k = 0; k < 4; k++) { ctx.globalAlpha = 0.14 + 0.12 * k; ctx.fill(bands[k]); }

    // nodes, projected
    for (let i = 0, k = 0; i < N; i++, k += 3) {
      const x = nv[k], y = nv[k + 1], z = nv[k + 2];
      nz[i] = x * c0 + y * c1 + z * c2;
      nx[i] = cx + R * (x * e0 + y * e1);
      ny[i] = cy - R * (x * u0 + y * u1 + z * u2);
    }
    // the mesh
    const m = new Path2D();
    for (let i = 0; i < S.mesh.length; i += 2) {
      const p = S.mesh[i], q = S.mesh[i + 1];
      if (nz[p] < 0.05 || nz[q] < 0.05) continue;
      m.moveTo(nx[p], ny[p]); m.lineTo(nx[q], ny[q]);
    }
    ctx.strokeStyle = C.mute; ctx.lineWidth = 0.8; ctx.globalAlpha = 0.3; ctx.stroke(m);
    // nodes, by colour
    const r0 = Math.max(1.7, R / 230);
    const byHue = C.hues.map(() => new Path2D()), people = new Path2D();
    for (let i = 0; i < N; i++) {
      if (nz[i] <= 0) continue;
      const r = named[i] ? r0 + 0.9 : r0;
      const p = named[i] ? people : byHue[hue[i]];
      p.moveTo(nx[i] + r, ny[i]); p.arc(nx[i], ny[i], r, 0, 2 * Math.PI);
    }
    byHue.forEach((p, h) => { ctx.fillStyle = C.hues[h]; ctx.globalAlpha = 0.75; ctx.fill(p); });
    ctx.fillStyle = C.human; ctx.globalAlpha = 0.85; ctx.fill(people);

    // gossip on the mesh: each pulse walks a fixed sequence of edges
    const gossip = new Path2D();
    const edges = S.mesh.length / 2;
    for (let j = 0; j < PULSES; j++) {
      const dur = 900 + (j % 5) * 120;
      const k = Math.floor((T + j * 337) / dur);
      const t = ((T + j * 337) % dur) / dur;
      const e = ((k * 7919 + j * 104729) % edges) * 2;
      const p = S.mesh[e], q = S.mesh[e + 1];
      if (nz[p] < 0.05 || nz[q] < 0.05) continue;
      const x = nx[p] + (nx[q] - nx[p]) * t, y = ny[p] + (ny[q] - ny[p]) * t;
      gossip.moveTo(x + 1.7, y); gossip.arc(x, y, 1.7, 0, 2 * Math.PI);
    }
    ctx.fillStyle = C.acc; ctx.globalAlpha = 0.75; ctx.fill(gossip);

    // groups at work
    const tau = T % S.period;
    const busy = new Map();
    ctx.lineCap = 'round';
    for (const g of groups) {
      const age = (tau - g.s + S.period) % S.period;
      if (age >= g.d) { g.now = null; continue; }
      const alpha = Math.min(1, age / 500) * (age > g.d - FADE ? Math.max(0, (g.d - age) / FADE) : 1);
      const color = C.hues[g.h];
      const spokes = new Path2D(), ties = new Path2D(), work = new Path2D();
      let joined = 1;
      for (const l of g.links) {
        const since = age - l.at;
        if (since < 0) continue;
        const last = l.n - 1;
        const head = Math.min(1, since / GROW) * last;
        const path = l.b === g.hub ? spokes : ties;
        let pen = false;
        for (let j = 0; j <= head; j++) {
          const k = 3 * (l.off + j), h = l.lift[j];
          const x = arcV[k], y = arcV[k + 1], z = arcV[k + 2];
          const d = x * c0 + y * c1 + z * c2;
          const sx = cx + R * h * (x * e0 + y * e1), sy = cy - R * h * (x * u0 + y * u1 + z * u2);
          // in front, or lifted clear of the rim
          const ok = d > 0 || h * Math.sqrt(Math.max(0, 1 - d * d)) > 1;
          l.xs[j] = sx; l.ys[j] = sy; l.ok[j] = ok ? 1 : 0;
          if (!ok) { pen = false; continue; }
          pen ? path.lineTo(sx, sy) : path.moveTo(sx, sy);
          pen = true;
        }
        if (head < last) continue;
        if (l.b === g.hub) joined++;
        for (const nd of [l.a, l.b]) { let gs = busy.get(nd); if (!gs) busy.set(nd, (gs = [])); if (!gs.includes(g)) gs.push(g); }
        // a contribution on its way
        const t = (since / (1600 + l.d * 900) + l.seed) % 1;
        const j = Math.min(last - 1, Math.floor(t * last)), f = t * last - j;
        if (l.ok[j]) {
          const x = l.xs[j] + (l.xs[j + 1] - l.xs[j]) * f, y = l.ys[j] + (l.ys[j + 1] - l.ys[j]) * f;
          work.moveTo(x + 2.3, y); work.arc(x, y, 2.3, 0, 2 * Math.PI);
        }
      }
      ctx.strokeStyle = color; ctx.fillStyle = color;
      ctx.globalAlpha = 0.7 * alpha; ctx.lineWidth = Math.max(1.3, R / 320); ctx.stroke(spokes);
      ctx.globalAlpha = 0.45 * alpha; ctx.lineWidth = 0.9; ctx.stroke(ties);
      ctx.globalAlpha = alpha; ctx.fill(work);
      g.now = { alpha, joined, color };
    }

    // working nodes: a ring with a segment for each group
    ctx.lineWidth = 2;
    for (const [nd, gs] of busy) {
      if (nz[nd] <= 0) continue;
      const x = nx[nd], y = ny[nd];
      const r = named[nd] ? r0 + 0.9 : r0;
      ctx.globalAlpha = 1; ctx.fillStyle = named[nd] ? C.human : C.hues[hue[nd]];
      ctx.beginPath(); ctx.arc(x, y, r, 0, 2 * Math.PI); ctx.fill();
      const seg = (2 * Math.PI) / gs.length, gap = gs.length > 1 ? 0.45 : 0;
      const ring = r + 2.6 + Math.min(gs.length, 4) * 0.5;
      gs.forEach((g, i) => {
        ctx.globalAlpha = g.now.alpha; ctx.strokeStyle = g.now.color;
        const a0 = -Math.PI / 2 + i * seg + gap / 2;
        ctx.beginPath(); ctx.arc(x, y, ring, a0, a0 + seg - gap); ctx.stroke();
      });
    }

    // labels: what each group works on, and how many nodes have connected so far.
    // Beside the hub where there is room and clear of the other labels; a label
    // keeps its side while it still fits, so it travels with the globe
    ctx.textAlign = 'left'; ctx.lineJoin = 'round'; ctx.lineWidth = 5; ctx.strokeStyle = C.bg;
    const placed = [];
    for (const g of groups) {
      if (!g.now || nz[g.hub] <= 0.1) { g.spot = -1; continue; }
      const x = nx[g.hub], y = ny[g.hub], w = g.w;
      const spots = [[x + 14, y - 4], [x - 14 - w, y - 4], [x - w / 2, y + 24], [x - w / 2, y - 30]];
      const free = ([sx, sy]) =>
        sx >= view.left && sx + w <= view.right - 4 && sy - 14 >= view.top && sy + 20 <= view.bottom &&
        !placed.some((b) => sx < b.x + b.w + 10 && sx + w + 10 > b.x && sy - 14 < b.y + 36 && sy + 22 > b.y);
      if (g.spot < 0 || !free(spots[g.spot])) g.spot = spots.findIndex(free);
      if (g.spot < 0) continue;
      const [tx, ty] = spots[g.spot];
      placed.push({ x: tx, y: ty - 14, w });
      ctx.globalAlpha = g.now.alpha;
      ctx.font = tf;
      ctx.strokeText(g.t, tx, ty); ctx.fillStyle = C.ink; ctx.fillText(g.t, tx, ty);
      ctx.font = sf;
      const sub = `${g.f}, ${g.now.joined} ${g.now.joined === 1 ? 'node' : 'nodes'} connected`;
      ctx.strokeText(sub, tx, ty + 16); ctx.fillStyle = g.now.color; ctx.fillText(sub, tx, ty + 16);
    }
    ctx.globalAlpha = 1;
  };

  // ---- run --------------------------------------------------------------------------
  const colors = () => {
    C = { ink: css('--ink'), mute: css('--mute'), line: css('--line'), bg: css('--bg'), panel: css('--panel'), acc: css('--acc'), hues: ['--s1', '--s2', '--s3', '--s4', '--s5', '--s6'].map(css), human: css('--human') };
  };
  // open with Africa, Europe and Asia in front, groups from the end of the loop still at work
  let T = S.period * 0.03;
  colors();
  size();
  draw(T);
  const recolor = () => { colors(); paintSphere(); draw(T); };
  new MutationObserver(recolor).observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme'] });
  matchMedia('(prefers-color-scheme: dark)').addEventListener('change', recolor);
  new ResizeObserver(() => { size(); draw(T); }).observe(box);
  // layout may shift as fonts load: measure again a moment later
  setTimeout(() => { measure(); fonts(); draw(T); }, 800);
  addEventListener('resize', () => { measure(); draw(T); });

  // drag to turn; the film keeps playing, the spin resumes from where it is left
  let drag = null;
  // while dragging the globe follows the pointer: the film's own turn since the
  // drag began is cancelled out
  const follow = () => {
    turn = drag.turn - drag.dx * 0.25 + (360 * (T - drag.T)) / S.period;
    tilt = Math.max(-50 - S.view[1], Math.min(50 - S.view[1], drag.tilt + drag.dy * 0.25));
  };
  canvas.addEventListener('pointerdown', (ev) => { drag = { x: ev.clientX, y: ev.clientY, dx: 0, dy: 0, turn, tilt, T }; canvas.setPointerCapture(ev.pointerId); });
  canvas.addEventListener('pointermove', (ev) => {
    if (!drag) return;
    drag.dx = ev.clientX - drag.x; drag.dy = ev.clientY - drag.y;
    follow();
    if (still) requestAnimationFrame(() => draw(T));
  });
  const up = () => (drag = null);
  canvas.addEventListener('pointerup', up);
  canvas.addEventListener('pointercancel', up);

  if (still) return;
  let visible = true, last = 0, drawn = 0;
  new IntersectionObserver(([en]) => (visible = en.isIntersecting)).observe(box);
  const loop = (now) => {
    const dt = Math.min(100, now - last);
    last = now;
    if (visible && !document.hidden) {
      T += dt;
      if (drag) follow();
      if (now - drawn >= 1000 / FPS - 2) { drawn = now; draw(T); }
    }
    requestAnimationFrame(loop);
  };
  requestAnimationFrame((now) => { last = now; loop(now); });
}
