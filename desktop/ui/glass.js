// Twyn's glass bodies, as in the twyn world: a solid of clear glass with light at its heart.
// Each pixel traces its ray into the solid (exact, from the solid's faces), bends it with
// a touch of colour dispersion, follows it to the back face and out again, and adds the
// inner light: a soft core, scattered glow, caustics and bright edges. A port of the
// world's optics shader to plain WebGL, so no 3D library is needed.
"use strict";

const GLASS_FRAGMENT = `
precision highp float;
uniform vec2 res;
uniform mat3 rot, rotInv;          // object -> view, and back
uniform vec4 planes[20];           // face normal and distance, unit-radius solid
uniform int count;
uniform vec3 tint;
uniform float breath, strike, zoom;

float traceGlass(vec3 p, vec3 dir, out vec3 back) {
  float t = 5.; back = vec3(0.);
  for (int i = 0; i < 20; i++) {
    if (i >= count) break;
    vec3 n = planes[i].xyz;
    float facing = dot(dir, n);
    if (facing > .0001) {
      float hit = (planes[i].w - dot(n, p)) / facing;
      if (hit < t && hit > .0001) { back = n; t = hit; }
    }
  }
  return t;
}

// Where the ray enters the solid, if it does.
bool enter(vec3 o, vec3 d, out float tIn) {
  float t0 = -1e9, t1 = 1e9;
  for (int i = 0; i < 20; i++) {
    if (i >= count) break;
    vec3 n = planes[i].xyz;
    float f = dot(d, n), gap = planes[i].w - dot(n, o);
    if (abs(f) < 1e-6) { if (gap < 0.) return false; continue; }
    float t = gap / f;
    if (f < 0.) t0 = max(t0, t); else t1 = min(t1, t);
  }
  tIn = t0;
  return t0 < t1 && t0 > 0.;
}

// The dark studio the glass sits in: a soft key light up and to the left, a cool fill.
vec3 room(vec2 q) {
  vec2 k = q - vec2(-.55, .7);
  return vec3(.010, .011, .014)
    + vec3(.22, .23, .25) * exp(-dot(k, k) * 3.2)
    + vec3(.03, .05, .08) * exp(-dot(q + vec2(.4, .9), q + vec2(.4, .9)) * 2.);
}
vec3 roomSplit(vec2 q, vec2 off) {
  return vec3(room(q + off * .973).r, room(q + off).g, room(q + off * 1.027).b);
}

float coreDistance(vec3 p, vec3 dir, float travel) {
  return length(p + dir * clamp(-dot(p, dir), 0., travel));
}

void main() {
  vec2 uv = (gl_FragCoord.xy * 2. - res) / min(res.x, res.y) / zoom;
  vec3 eye = vec3(0., 0., 3.6), look = normalize(vec3(uv * .34, -1.));
  vec3 o = rotInv * eye, ray = rotInv * look;
  float light = breath + .74 * strike;
  float tIn;
  if (!enter(o, ray, tIn)) {
    // Outside the body: nothing. Its glow comes from the bloom pass, from real light.
    gl_FragColor = vec4(0.);
    return;
  }
  vec3 p = o + ray * tIn;
  // Smooth the normal across faces near an edge, and light the edges themselves.
  vec3 normal = vec3(0.); float weight = 0.;
  for (int i = 0; i < 20; i++) {
    if (i >= count) break;
    float gap = max(0., planes[i].w - dot(planes[i].xyz, p));
    float w = exp(-gap * 56.); normal += planes[i].xyz * w; weight += w;
  }
  normal = normalize(normal);
  float edge = clamp(weight - 1., 0., 1.);
  float fresnel = pow(1. - clamp(-dot(ray, normal), 0., 1.), 4.);
  const float ior = 1.24;
  vec3 inside = refract(ray, normal, 1. / ior), rear;
  float travel = traceGlass(p, inside, rear);
  vec3 exitPoint = p + inside * travel;
  vec3 outgoing = refract(inside, -rear, ior);
  bool trapped = dot(outgoing, outgoing) < .01;
  vec3 bounce = reflect(inside, rear);
  if (trapped) outgoing = bounce;
  vec3 bend = normalize(rot * outgoing) - normalize(rot * ray);
  vec2 shift = .24 * bend.xy + .12 * travel * (rot * (inside - ray)).xy;
  vec3 transmission = roomSplit(uv, shift) * exp(-travel * vec3(1.14, .97, .86));
  vec3 reflected = normalize(rot * reflect(ray, normal));
  float strip = dot(reflected, normalize(vec3(-.57, .75, .34)));
  float softbox = smoothstep(.64, .99, strip) * .125 + .04 * pow(abs(reflected.y), 12.);
  vec3 surface = room(uv + .39 * reflected.xy) * (.28 + fresnel) + vec3(softbox + .065 * fresnel);
  float r = coreDistance(p, inside, travel);
  float blur = .075 + .055 * travel + .04 * fresnel;
  float center = exp(-r * r / (blur * blur));
  float radial = length(cross(p, ray));
  center = max(center, .90 * exp(-radial * radial / .0225));
  float scatter = exp(-4.2 * radial);
  vec3 second;
  float reflectedR = coreDistance(exitPoint, bounce, traceGlass(exitPoint, bounce, second));
  float caustic = exp(-reflectedR * 5.) * (trapped ? .67 : .18);
  float spill = (.24 + .3 * strike) * sqrt(edge) + .095 * fresnel;
  vec3 inner = tint * light * (.36 * scatter + .30 * exp(-3.6 * r) + .83 * center + caustic + spill);
  vec3 lit = transmission + surface + inner;
  lit += vec3(.14 * center + .16 * edge * edge) * light;
  gl_FragColor = vec4(pow(clamp(lit, 0., 1.), vec3(1. / 2.2)), 1.);
}`;

const GLASS_VERTEX = "attribute vec2 a; void main(){ gl_Position = vec4(a, 0., 1.); }";

// Bloom passes (see glass()). Each draws one screen-sized quad.
const POST_VERTEX = "attribute vec2 a; varying vec2 uv; void main(){ uv = a * .5 + .5; gl_Position = vec4(a, 0., 1.); }";
const BRIGHT_FRAGMENT = `
precision mediump float;
varying vec2 uv;
uniform sampler2D src;
uniform vec2 texel;
uniform float threshold;
void main() {
  // Four samples per quarter-size pixel, then keep only what's bright, softly.
  vec3 c = (texture2D(src, uv + texel * vec2(-1., -1.)).rgb + texture2D(src, uv + texel * vec2(1., -1.)).rgb
          + texture2D(src, uv + texel * vec2(-1., 1.)).rgb + texture2D(src, uv + texel * vec2(1., 1.)).rgb) * .25;
  float b = max(c.r, max(c.g, c.b));
  gl_FragColor = vec4(c * smoothstep(threshold, threshold + .35, b), 1.);
}`;
const BLUR_FRAGMENT = `
precision mediump float;
varying vec2 uv;
uniform sampler2D src;
uniform vec2 dir;
void main() {
  // A 9-tap Gaussian in five reads (linear filtering does the rest).
  vec3 c = texture2D(src, uv).rgb * .227027;
  c += (texture2D(src, uv + dir * 1.384615).rgb + texture2D(src, uv - dir * 1.384615).rgb) * .316216;
  c += (texture2D(src, uv + dir * 3.230769).rgb + texture2D(src, uv - dir * 3.230769).rgb) * .070270;
  gl_FragColor = vec4(c, 1.);
}`;
const COMPOSITE_FRAGMENT = `
precision mediump float;
varying vec2 uv;
uniform sampler2D scene, glow;
uniform float strength;
void main() {
  vec4 s = texture2D(scene, uv);
  vec3 b = texture2D(glow, uv).rgb * strength;
  vec3 c = min(s.rgb + b * (1. - .4 * s.a), vec3(1.));
  // Premultiplied: the glow is its own coverage over the page behind.
  gl_FragColor = vec4(c, max(s.a, max(c.r, max(c.g, c.b))));
}`;

/** A solid's faces as planes (outward normal, distance from the centre), from its corners. */
function facePlanes(shape) {
  const v = solid(shape);
  const sub = (a, b) => [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
  const dot = (a, b) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
  const cross = (a, b) => [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
  const planes = [];
  for (let i = 0; i < v.length; i++) for (let j = i + 1; j < v.length; j++) for (let k = j + 1; k < v.length; k++) {
    let n = cross(sub(v[j], v[i]), sub(v[k], v[i]));
    const len = Math.hypot(...n);
    if (len < 1e-6) continue;
    n = n.map((x) => x / len);
    let w = dot(n, v[i]);
    if (w < 0) { n = n.map((x) => -x); w = -w; }
    // A face: every corner lies on or behind this plane.
    if (v.some((p) => dot(n, p) > w + 1e-5)) continue;
    if (planes.some((q) => dot(q, n) > 0.9999)) continue;
    planes.push([...n, w]);
  }
  return planes;
}

/** Rotation for a turn of the body: the same tumble as the terminal app's shapes. */
function tumble(turn, pitch) {
  const [sa, ca] = [Math.sin(turn), Math.cos(turn)];
  const [sb, cb] = [Math.sin(pitch), Math.cos(pitch)];
  // Y rotation, then X rotation; columns for WebGL.
  const ry = [ca, 0, -sa, 0, 1, 0, sa, 0, ca];
  const rx = [1, 0, 0, 0, cb, sb, 0, -sb, cb];
  const m = new Array(9).fill(0);
  for (let c = 0; c < 3; c++) for (let r = 0; r < 3; r++)
    for (let k = 0; k < 3; k++) m[c * 3 + r] += rx[k * 3 + r] * ry[c * 3 + k];
  const t = [m[0], m[3], m[6], m[1], m[4], m[7], m[2], m[5], m[8]];
  return [m, t];
}

// Keep the wake cycle across renderer switches and separate from tool animations.
class WakeLight {
  status = "idle";
  progress = 0;
  level = 0;
  light = 0;
  energy = 0;

  update({status, percent, stage}) {
    if (status === "loading") {
      if (this.status !== "loading") this.progress = 0;
      // A finished download is only the first part of starting a model.
      const loading = /^(loading the model|waking )/i.test(stage || "");
      const part = Math.min(1, Math.max(0, (percent || 0) / 100));
      this.progress = Math.max(this.progress, loading ? .18 + .82 * part : .18 * part);
    }
    this.status = status;
    if (reducedMotion) this.step(0);
  }

  step(dt) {
    const ready = this.status === "ready", loading = this.status === "loading";
    const target = ready ? 1 : loading ? .19 + .65 * this.progress : 0;
    const rate = target < this.level ? 5 : ready ? 1.9 : 1.15;
    this.level += (target - this.level) * (reducedMotion ? 1 : 1 - Math.exp(-rate * dt));
    if (this.level < .002 && !target) this.level = 0;
    // The renderer already breathes. A second pulse here used to black out the core.
    this.light = this.level;
    this.energy = this.level * this.level;
  }
}

// Publish the rendered pose, never pointer coordinates or a screen image.
let lastMirror = -Infinity, sendingMirror = false;
function mirrorPose(spin, q, time, breath, strike, a, b, mix, written) {
  const now = performance.now();
  if (!(now < window.mirrorUntil) || document.hidden || sendingMirror || now-lastMirror<30) return;
  lastMirror=now;
  sendingMirror=true;
  const frame=[q.x,q.y,q.z,q.w,time,breath,strike,a,b,mix,written,spin.yaw,spin.pitch];
  window.__TAURI__.core.invoke("mirror_pose",{frame}).catch(()=>{}).finally(()=>{sendingMirror=false;});
}
function syncSpin(spin,[yaw,pitch,vx,vy]) {
  if (!spin.held) Object.assign(spin,{yaw,pitch,vx,vy,idle:0});
}
function animateGlass(canvas, speed, draw, dispose, wake) {
  const spin = new Spin({ base: speed, chat: !!wake });
  let activity = 0, target = 0, phase = 0, light = 0, flash = 0;
  let voice = 0, beat = 0, momentum = 0;
  let last = performance.now(), raf;
  const paint = () => {
    const breath=(wake?.light ?? 1) * (0.78 + 0.17 * activity + 0.12 * Math.sin(phase));
    draw(spin.yaw, spin.pitch, breath, light);
    if(wake && window.mirrorUntil) {
      const x=spin.pitch/2,y=spin.yaw/2,s=Math.sin,c=Math.cos;
      mirrorPose(spin,{x:s(x)*c(y),y:c(x)*s(y),z:s(x)*s(y),w:c(x)*c(y)},performance.now()/1000,breath,light,0,0,1,-1);
    }
  };

  function frame(now) {
    // Performance mode: half the frames.
    if (visuals.lite && now - last < 32) { raf = requestAnimationFrame(frame); return; }
    const dt = Math.min(0.05, Math.max(0, (now - last) / 1000));
    last = now;
    activity += (target - activity) * (1 - Math.exp(-5 * dt));
    wake?.step(dt);
    phase += dt * (1.6 + 2.6 * activity);
    // Merge closely spaced text updates into a soft beat, without queuing flashes.
    const pulse = voice * (0.7 + 0.3 * Math.cos((now - beat) * Math.PI / 200));
    light += (Math.max(flash, pulse) - light) * (1 - Math.exp(-24 * dt));
    // Integrate the speech envelope rather than counting model-dependent chunks.
    // Drive builds while words arrive, then friction carries the turn into idle.
    momentum += (2.8 * voice - momentum) * (1 - Math.exp(-dt * (voice > 0.2 ? 1.35 : 0.9)));
    voice *= Math.exp(-6 * dt);
    flash *= Math.exp(-3 * dt);
    spin.step(dt, speed * 0.3 * activity + (wake ? .32 : 1) * momentum, wake?.energy);
    paint();
    if (!reducedMotion) raf = requestAnimationFrame(frame);
  }
  let reset;
  function strike() {
    if (!reducedMotion) { flash = 1; return; }
    clearTimeout(reset);
    light = .6;
    paint();
    reset = setTimeout(() => { light = 0; paint(); }, 220);
  }
  const detach = canvas.classList.contains("twyn-glass")
    ? grabbable(canvas, spin, strike, reducedMotion ? paint : null)
    : null;
  raf = requestAnimationFrame(frame);
  return {
    strike,
    speak() {
      if (reducedMotion) return;
      if (voice < 0.14) beat = performance.now();
      voice = 1;
    },
    busy(on) { target = on ? 1 : 0; },
    repaint: paint,
    syncSpin(data) { syncSpin(spin,data); },
    stop() { clearTimeout(reset); detach?.(); cancelAnimationFrame(raf); dispose?.(); },
  };
}

function flatGlass(canvas, { shape = "icosahedron", color = "#9fe0ff", speed = 0.6, wake }) {
  return animateGlass(canvas, speed, (yaw, pitch, breath, light) =>
    drawSolid(canvas, shape, yaw, "#e8edf2", color, 1, pitch, light, wake ? Math.min(1, breath + light) : 1), null, wake);
}

function lightweightGlass(canvas, { shape = "icosahedron", color = "#9fe0ff", speed = 0.6, zoom = 1, wake } = {}) {
  // The silhouette is inside the fragment shader, not at a triangle boundary.
  // Supersample the small chat canvas instead of multisampling the full quad.
  const chat = canvas.classList.contains("twyn-glass");
  const gl = canvas.getContext("webgl", { premultipliedAlpha: true, antialias: false, alpha: true,
    preserveDrawingBuffer: chat, failIfMajorPerformanceCaveat: true });
  if (!gl) return flatGlass(canvas, {shape, color, speed, wake});
  const compile = (type, src) => {
    const s = gl.createShader(type);
    gl.shaderSource(s, src);
    gl.compileShader(s);
    if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) throw new Error(gl.getShaderInfoLog(s));
    return s;
  };
  const prog = gl.createProgram();
  gl.attachShader(prog, compile(gl.VERTEX_SHADER, GLASS_VERTEX));
  gl.attachShader(prog, compile(gl.FRAGMENT_SHADER, GLASS_FRAGMENT));
  gl.bindAttribLocation(prog, 0, "a");
  gl.linkProgram(prog);
  gl.useProgram(prog);
  gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]), gl.STATIC_DRAW);
  const a = gl.getAttribLocation(prog, "a");
  gl.enableVertexAttribArray(a);
  gl.vertexAttribPointer(a, 2, gl.FLOAT, false, 0, 0);
  const u = (n) => gl.getUniformLocation(prog, n);
  const planes = facePlanes(shape);
  gl.uniform4fv(u("planes"), new Float32Array(planes.flat().concat(new Array((20 - planes.length) * 4).fill(0))));
  gl.uniform1i(u("count"), planes.length);
  // Linear light, evened out so a white twyn glows no harder than a coloured one.
  const lin = rgb(color).map((c) => (c / 255) ** 2.2);
  const peak = Math.max(...lin, 0.05);
  gl.uniform3fv(u("tint"), lin.map((c) => (c / peak) * 0.95));
  gl.uniform1f(u("zoom"), zoom);
  gl.clearColor(0, 0, 0, 0);

  // Bloom, like a camera: the brightest light the glass renders (its core, lit edges,
  // caustics) is pulled out at a quarter of the size, blurred, and laid back on top.
  const post = (fragment) => {
    const p = gl.createProgram();
    gl.attachShader(p, compile(gl.VERTEX_SHADER, POST_VERTEX));
    gl.attachShader(p, compile(gl.FRAGMENT_SHADER, fragment));
    gl.bindAttribLocation(p, 0, "a");
    gl.linkProgram(p);
    return p;
  };
  const bright = post(BRIGHT_FRAGMENT), blur = post(BLUR_FRAGMENT), mix = post(COMPOSITE_FRAGMENT);
  const target = () => {
    const tex = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, tex);
    for (const [k, v] of [[gl.TEXTURE_MIN_FILTER, gl.LINEAR], [gl.TEXTURE_MAG_FILTER, gl.LINEAR],
      [gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE], [gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE]]) gl.texParameteri(gl.TEXTURE_2D, k, v);
    const fb = gl.createFramebuffer();
    return { tex, fb, w: 0, h: 0 };
  };
  const sized = (t, w, h) => {
    if (t.w === w && t.h === h) return;
    Object.assign(t, { w, h });
    gl.bindTexture(gl.TEXTURE_2D, t.tex);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, w, h, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
    gl.bindFramebuffer(gl.FRAMEBUFFER, t.fb);
    gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, t.tex, 0);
  };
  const scene = target(), glowA = target(), glowB = target();
  const pass = (program, into, w, h, inputs, set) => {
    gl.useProgram(program);
    gl.bindFramebuffer(gl.FRAMEBUFFER, into ? into.fb : null);
    gl.viewport(0, 0, w, h);
    inputs.forEach((t, i) => {
      gl.activeTexture(gl.TEXTURE0 + i);
      gl.bindTexture(gl.TEXTURE_2D, t.tex);
    });
    set?.((n) => gl.getUniformLocation(program, n));
    gl.clear(gl.COLOR_BUFFER_BIT);
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
  };

  return animateGlass(canvas, speed, (yaw, pitch, breath, light) => {
    const lite = visuals.lite;
    const dpr = lite ? 1 : chat ? 1.6 : Math.min(window.devicePixelRatio || 1, 2);
    const w = Math.round(canvas.clientWidth * dpr), h = Math.round(canvas.clientHeight * dpr);
    if (!w || !h) return;
    if (canvas.width !== w || canvas.height !== h) { canvas.width = w; canvas.height = h; }
    const [m, inv] = tumble(yaw, pitch);
    gl.useProgram(prog);
    gl.uniformMatrix3fv(u("rot"), false, m);
    gl.uniformMatrix3fv(u("rotInv"), false, inv);
    gl.uniform2f(u("res"), w, h);
    gl.uniform1f(u("breath"), breath);
    gl.uniform1f(u("strike"), light);
    if (lite) {
      // Performance mode: the glass alone, straight to the screen.
      gl.bindFramebuffer(gl.FRAMEBUFFER, null);
      gl.viewport(0, 0, w, h);
      gl.clear(gl.COLOR_BUFFER_BIT);
      gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
      return;
    }
    const qw = Math.max(1, Math.ceil(w / 4)), qh = Math.max(1, Math.ceil(h / 4));
    sized(scene, w, h); sized(glowA, qw, qh); sized(glowB, qw, qh);
    pass(prog, scene, w, h, []);
    pass(bright, glowA, qw, qh, [scene], (n) => {
      gl.uniform1i(n("src"), 0);
      gl.uniform2f(n("texel"), 1 / w, 1 / h);
      gl.uniform1f(n("threshold"), 0.46);
    });
    // Two rounds of blur, the second twice as wide: a tight glow and a soft spread.
    for (const spread of [1, 2.2]) {
      pass(blur, glowB, qw, qh, [glowA], (n) => { gl.uniform1i(n("src"), 0); gl.uniform2f(n("dir"), spread / qw, 0); });
      pass(blur, glowA, qw, qh, [glowB], (n) => { gl.uniform1i(n("src"), 0); gl.uniform2f(n("dir"), 0, spread / qh); });
    }
    pass(mix, null, w, h, [scene, glowA], (n) => {
      gl.uniform1i(n("scene"), 0);
      gl.uniform1i(n("glow"), 1);
      gl.uniform1f(n("strength"), 0.95 + 0.8 * light);
    });
  }, () => gl.getExtension("WEBGL_lose_context")?.loseContext(), wake);
}


/**
 * The words floating above a twyn (what it's doing): plain glowing text, no box. Lives in
 * the canvas's parent, so it survives a change of renderer.
 */
function twynWords(host) {
  const el = document.createElement("div");
  el.className = "twyn-words out";
  el.setAttribute("aria-live", "polite");
  host.append(el);
  let shown = "", timer = 0;
  return {
    say(text) {
      if (text === shown) return;
      shown = text;
      el.classList.add("out");
      clearTimeout(timer);
      if (!text) return;
      timer = setTimeout(() => {
        const dots = text.endsWith("…");
        el.textContent = dots ? text.slice(0, -1) : text;
        if (dots) el.append(Object.assign(document.createElement("span"), { className: "dots" }));
        el.classList.remove("out");
      }, 180);
    },
    remove() { clearTimeout(timer); el.remove(); },
  };
}

// Chat uses the world's glass, performance mode uses the lighter shader, and
// a broken graphics context falls back to a 2D canvas.
let characterFactory = window.twynCharacter || null;
window.addEventListener("twyn-character-ready", () => { characterFactory = window.twynCharacter || null; });

function glass(canvas, options = {}) {
  if (!canvas.classList.contains("twyn-glass")) return lightweightGlass(canvas, options);

  const wake = new WakeLight();
  options = { ...options, wake };
  const words = twynWords(canvas.parentElement);
  let current = null, usingWorld = false, stopped = false, doing = null;
  const wanted = () => !options.software && !!characterFactory && !visuals.lite;

  function lost(event) {
    if (stopped || event.target !== canvas) return;
    // A lost WebGL context cannot paint the next frame. Keep the wake state
    // and switch this body to the 2D renderer until the next model change.
    options.software = true;
    start();
  }
  function start() {
    if (stopped) return;
    canvas.removeEventListener?.("webglcontextlost", lost);
    current?.stop();
    // A WebGL canvas keeps its first context, so a change of renderer needs a fresh canvas.
    if (current) {
      const fresh = canvas.cloneNode(false);
      canvas.replaceWith(fresh);
      canvas = fresh;
    }
    usingWorld = wanted();
    try {
      current = options.software ? flatGlass(canvas, options)
        : usingWorld ? characterFactory(canvas, { ...options, words }) : lightweightGlass(canvas, options);
    } catch (err) {
      window.__TAURI__?.core.invoke("ui_log", { message: `character: ${err}` }).catch(() => {});
      const fresh = canvas.cloneNode(false);
      canvas.replaceWith(fresh);
      canvas = fresh;
      usingWorld = false;
      // A failed shader can leave the canvas bound to a broken WebGL context.
      // Never retry the same failing shader while opening the chat.
      current = flatGlass(canvas, options);
    }
    if (!options.software) canvas.addEventListener?.("webglcontextlost", lost);
    if (doing) activity(...doing);
  }
  function activity(kind, text = "") {
    doing = [kind, text];
    if (usingWorld) current?.activity?.(kind, text);
    else {
      // The lightweight glass doesn't change form: its words sit just above it.
      words.say(text);
    }
  }
  const onChange = () => { if (wanted() !== usingWorld) start(); };
  window.addEventListener("visuals", onChange);
  window.addEventListener("twyn-character-ready", onChange);
  start();

  return {
    activity,
    syncSpin(data) { current?.syncSpin?.(data); },
    engine(state) {
      wake.update(state);
      if (reducedMotion) current?.repaint?.();
    },
    strike() { current?.strike(); },
    speak() { current?.speak(); },
    busy(on) { current?.busy(on); },
    stop() {
      stopped = true;
      canvas.removeEventListener?.("webglcontextlost", lost);
      window.removeEventListener("visuals", onChange);
      window.removeEventListener("twyn-character-ready", onChange);
      current?.stop();
      words.remove();
    },
  };
}
