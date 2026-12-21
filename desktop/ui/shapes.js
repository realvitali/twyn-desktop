// Drawing for Twyn's window: the twinkling starfield behind everything, and the spinning
// wireframe solids (with a glowing orb at their heart) that stand for each twyn.
"use strict";

const reducedMotion = window.matchMedia("(prefers-reduced-motion: reduce)").matches;

/**
 * Performance mode (Settings): fewer visual effects for slower computers. No bloom, glass
 * drawn at lower resolution, still stars, animations at 30 frames a second. Remembered here.
 */
const visuals = {
  lite: (() => { try { return localStorage.getItem("performance") === "on"; } catch { return false; } })(),
  /** Whether the user ever chose; until then Twyn picks for the hardware. */
  get chosen() { try { return localStorage.getItem("performance") != null; } catch { return false; } },
  set(on) {
    this.lite = on;
    try { localStorage.setItem("performance", on ? "on" : "off"); } catch {}
    window.dispatchEvent(new Event("visuals"));
  },
};

/** The five Platonic solids on a unit sphere, as in the terminal app. */
function solid(name) {
  const phi = (1 + Math.sqrt(5)) / 2;
  let v = [];
  const cube = () => [...Array(8).keys()].map((i) => [(i & 1) * 2 - 1, ((i >> 1) & 1) * 2 - 1, ((i >> 2) & 1) * 2 - 1]);
  if (name === "tetrahedron") v = [[1, 1, 1], [1, -1, -1], [-1, 1, -1], [-1, -1, 1]];
  else if (name === "cube") v = cube();
  else if (name === "octahedron") v = [[1, 0, 0], [-1, 0, 0], [0, 1, 0], [0, -1, 0], [0, 0, 1], [0, 0, -1]];
  else if (name === "dodecahedron") {
    const r = 1 / phi;
    v = cube();
    for (const a of [-1, 1]) for (const b of [-1, 1]) v.push([0, a * r, b * phi], [a * r, b * phi, 0], [b * phi, 0, a * r]);
  } else {
    for (const a of [-1, 1]) for (const b of [-phi, phi]) v.push([0, a, b], [a, b, 0], [b, 0, a]);
  }
  return v.map((p) => {
    const n = Math.hypot(...p);
    return p.map((x) => x / n);
  });
}

/** Edges: every pair of vertices at the shortest distance. */
function edges(v) {
  const d = (a, b) => (a[0] - b[0]) ** 2 + (a[1] - b[1]) ** 2 + (a[2] - b[2]) ** 2;
  let min = Infinity;
  for (let i = 0; i < v.length; i++) for (let j = i + 1; j < v.length; j++) min = Math.min(min, d(v[i], v[j]));
  const out = [];
  for (let i = 0; i < v.length; i++) for (let j = i + 1; j < v.length; j++) if (d(v[i], v[j]) < min * 1.01) out.push([i, j]);
  return out;
}

const cache = new Map();
function geometry(name) {
  if (!cache.has(name)) {
    const v = solid(name);
    cache.set(name, { v, e: edges(v) });
  }
  return cache.get(name);
}

function rgb(hex) {
  const m = /^#?([0-9a-f]{6})$/i.exec(hex || "");
  const n = m ? parseInt(m[1], 16) : 0xcfd6dd;
  return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
}

/**
 * Draw one frame of a spinning solid. `orb` is a hex color for the glowing heart, or null.
 * `turn` is the rotation in radians.
 */
function drawSolid(canvas, shape, turn, color, orb, scale = 1, pitch = turn * 0.6 + 0.5, light = 0) {
  const dpr = canvas.classList.contains("twyn-glass") ? 2 : window.devicePixelRatio || 1;
  const w = canvas.clientWidth, h = canvas.clientHeight;
  if (!w || !h) return;
  if (canvas.width !== Math.round(w * dpr)) { canvas.width = Math.round(w * dpr); canvas.height = Math.round(h * dpr); }
  const ctx = canvas.getContext("2d");
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx.clearRect(0, 0, w, h);
  const r = Math.min(w, h) * 0.36 * scale;
  const cx = w / 2, cy = h / 2;
  if (orb) {
    const [or, og, ob] = rgb(orb);
    const pulse = 1 + 0.1 * Math.sin(turn * 2.4) + 0.45 * light;
    const g = ctx.createRadialGradient(cx, cy, 0, cx, cy, r * 0.75 * pulse);
    g.addColorStop(0, "rgba(255,255,255,0.95)");
    g.addColorStop(0.25, `rgba(${or},${og},${ob},0.75)`);
    g.addColorStop(1, `rgba(${or},${og},${ob},0)`);
    ctx.fillStyle = g;
    ctx.beginPath();
    ctx.arc(cx, cy, r * 0.75 * pulse, 0, Math.PI * 2);
    ctx.fill();
  }
  const { v, e } = geometry(shape);
  const [sa, ca] = [Math.sin(turn), Math.cos(turn)];
  const [sb, cb] = [Math.sin(pitch), Math.cos(pitch)];
  const p = v.map(([x0, y0, z0]) => {
    const x = x0 * ca + z0 * sa, z1 = -x0 * sa + z0 * ca;
    const y = y0 * cb - z1 * sb, z = y0 * sb + z1 * cb;
    return [cx + x * r, cy + y * r, z];
  });
  const [cr, cg, cbl] = rgb(color);
  ctx.lineCap = "round";
  ctx.shadowColor = `rgba(${cr},${cg},${cbl},0.9)`;
  [...e].sort((a, b) => p[a[0]][2] + p[a[1]][2] - (p[b[0]][2] + p[b[1]][2])).forEach(([i, j]) => {
    const depth = ((p[i][2] + p[j][2]) / 2 + 1) / 2; // 0 back .. 1 front
    ctx.strokeStyle = `rgba(${cr},${cg},${cbl},${0.25 + 0.75 * depth})`;
    ctx.lineWidth = 1 + 1.4 * depth;
    ctx.shadowBlur = dpr * (4 + 10 * depth);
    ctx.beginPath();
    ctx.moveTo(p[i][0], p[i][1]);
    ctx.lineTo(p[j][0], p[j][1]);
    ctx.stroke();
  });
  ctx.shadowBlur = 0;
}

/** Keep a solid spinning on a canvas until the returned stop function is called. */
function spin(canvas, shape, color, orb, speed = 0.9, scale = 1) {
  let raf = 0, stopped = false;
  const start = performance.now() - Math.random() * 4000;
  const frame = (now) => {
    if (stopped) return;
    drawSolid(canvas, shape, ((now - start) / 1000) * speed, color, orb, scale);
    if (!reducedMotion) raf = requestAnimationFrame(frame);
  };
  raf = requestAnimationFrame(frame);
  return () => { stopped = true; cancelAnimationFrame(raf); };
}

/** The starfield: slowly drifting stars that twinkle, as in the twyn world. */
function stars(canvas) {
  const ctx = canvas.getContext("2d");
  let list = [], w = 0, h = 0;
  const resize = () => {
    const dpr = window.devicePixelRatio || 1;
    w = canvas.clientWidth; h = canvas.clientHeight;
    canvas.width = Math.round(w * dpr); canvas.height = Math.round(h * dpr);
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    const count = Math.round((w * h) / 9000);
    list = Array.from({ length: count }, () => ({
      x: Math.random() * w, y: Math.random() * h,
      r: Math.random() < 0.92 ? 0.4 + Math.random() * 0.7 : 1.1 + Math.random() * 0.6,
      phase: Math.random() * Math.PI * 2, rate: 0.4 + Math.random() * 1.6,
      drift: 2 + Math.random() * 6, tint: Math.random() < 0.15,
    }));
  };
  resize();
  window.addEventListener("resize", resize);
  let last = performance.now();
  const frame = (now) => {
    const dt = Math.min(0.1, (now - last) / 1000);
    last = now;
    ctx.clearRect(0, 0, w, h);
    for (const s of list) {
      s.x -= s.drift * dt;
      if (s.x < -2) { s.x = w + 2; s.y = Math.random() * h; }
      const a = 0.25 + 0.75 * (0.5 + 0.5 * Math.sin(now / 1000 * s.rate + s.phase)) ** 2;
      ctx.fillStyle = s.tint ? `rgba(190,230,255,${a})` : `rgba(255,255,255,${a})`;
      if (s.r > 1.1) { ctx.shadowColor = "rgba(255,255,255,0.8)"; ctx.shadowBlur = 6 * a; }
      ctx.beginPath();
      ctx.arc(s.x, s.y, s.r, 0, Math.PI * 2);
      ctx.fill();
      ctx.shadowBlur = 0;
    }
    // Performance mode: one still sky, redrawn only when the window changes size.
    if (!reducedMotion && !visuals.lite) requestAnimationFrame(frame);
    else running = false;
  };
  let running = true;
  const wake = () => {
    if (running) return;
    running = true;
    last = performance.now();
    requestAnimationFrame(frame);
  };
  window.addEventListener("resize", () => { if (!running) { running = true; requestAnimationFrame(frame); } });
  window.addEventListener("visuals", wake);
  requestAnimationFrame(frame);
}
