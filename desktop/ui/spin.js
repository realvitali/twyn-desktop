// Grab-and-throw rotation for a twyn's body. While held it turns under your pointer; let go
// and it keeps the speed of your flick, coasts with friction (a hard throw coasts longer),
// and its own idle tumble fades back in as it slows, with no snap.
export class Spin {
  constructor({ base = 0.6, friction = 1.1, maxSpeed = 45 } = {}) {
    this.base = base;           // idle tumble, radians a second
    this.friction = friction;   // how quickly a throw dies down
    this.maxSpeed = maxSpeed;
    this.yaw = Math.random() * 6;
    this.pitch = this.yaw * 0.6 + 0.5;
    this.vx = 0;                // thrown speed, radians a second
    this.vy = 0;
    this.held = false;
    this.idle = 1;              // how much of the idle tumble is showing (0..1)
    this.extra = 0;             // added idle speed (busy, speaking), eased
    this.samples = [];
  }
  grab() {
    this.held = true;
    this.samples = [];
  }
  /** Pointer moved by (dx, dy) pixels over a body `size` pixels wide. */
  drag(dx, dy, size, now) {
    const k = Math.PI / Math.max(1, size);
    this.yaw += dx * k;
    this.pitch += dy * k;
    this.samples.push({ t: now, dx: dx * k, dy: dy * k });
    while (this.samples.length && now - this.samples[0].t > 90) this.samples.shift();
  }
  /** Let go: the speed of the last ~90 ms of movement becomes the throw. */
  release(now) {
    this.held = false;
    const recent = this.samples.filter((s) => now - s.t < 90);
    const span = recent.length > 1 ? (recent.at(-1).t - recent[0].t) / 1000 : 0;
    if (span > 0.008) {
      const sx = recent.slice(1).reduce((a, s) => a + s.dx, 0);
      const sy = recent.slice(1).reduce((a, s) => a + s.dy, 0);
      const clamp = (v) => Math.max(-this.maxSpeed, Math.min(this.maxSpeed, v));
      this.vx = clamp(sx / span);
      this.vy = clamp(sy / span);
    }
    this.samples = [];
  }
  /** A tap without a drag: a small friendly spin. */
  flick() {
    this.vx += 5;
    this.vy -= 1.5;
  }
  step(dt, extraTarget = 0) {
    this.extra += (extraTarget - this.extra) * (1 - Math.exp(-4 * dt));
    if (this.held) {
      this.idle = 0;
      return;
    }
    const speed = Math.hypot(this.vx, this.vy);
    // Gentler friction at high speed, so a hard throw sails before it slows.
    const k = this.friction * (0.55 + 0.45 / (1 + speed / 12));
    const decay = Math.exp(-k * dt);
    this.vx *= decay;
    this.vy *= decay;
    // The idle tumble returns as the throw fades: fully back once it's about idle speed.
    const settled = 1 - Math.min(1, Math.max(0, (speed - this.base) / (this.base * 6)));
    this.idle += (settled - this.idle) * (1 - Math.exp(-2.5 * dt));
    const tumble = (this.base + this.extra) * this.idle;
    this.yaw += (tumble + this.vx) * dt;
    this.pitch += (tumble * 0.6 + this.vy) * dt;
  }
}

/** Wire pointer grabbing and throwing on `el` to `spin`. Calls onTouch at first contact. */
export function grabbable(el, spin, onTouch) {
  let last = null;
  el.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    el.setPointerCapture(e.pointerId);
    last = { x: e.clientX, y: e.clientY, moved: 0, id: e.pointerId };
    spin.grab();
    onTouch?.(e);
  });
  el.addEventListener("pointermove", (e) => {
    if (!last || e.pointerId !== last.id) return;
    const dx = e.clientX - last.x, dy = e.clientY - last.y;
    last.x = e.clientX; last.y = e.clientY;
    last.moved += Math.abs(dx) + Math.abs(dy);
    spin.drag(dx, dy, el.clientWidth * 0.6, e.timeStamp);
  });
  const up = (e) => {
    if (!last || e.pointerId !== last.id) return;
    spin.release(e.timeStamp);
    if (last.moved < 4) spin.flick();
    last = null;
  };
  el.addEventListener("pointerup", up);
  el.addEventListener("pointercancel", up);
}
