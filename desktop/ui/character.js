// The chat twyn: the world's glass (twyn.chat's optics shader, optics.js) bending the app's
// real stars, changing into a globe, a page or a ring to show what the twyn is doing.
// Performance mode and the setup screens use the lightweight glass in glass.js instead.
import * as THREE from "./vendor/three/three.module.min.js";
import { glassVertex } from "./optics.js";
import { EffectComposer } from "./vendor/three/jsm/postprocessing/EffectComposer.js";
import { RenderPass } from "./vendor/three/jsm/postprocessing/RenderPass.js";
import { UnrealBloomPass } from "./vendor/three/jsm/postprocessing/UnrealBloomPass.js";
import { OutputPass } from "./vendor/three/jsm/postprocessing/OutputPass.js";
import { ShaderPass } from "./vendor/three/jsm/postprocessing/ShaderPass.js";


// The world's optics, traced through a body that can change shape. Everything from
// "fresnel" down is the world's shader; what's new is finding the surface by sphere tracing
// a shape that blends between forms, and what each form shows on its surface.
const FRAG = `
varying vec3 localPoint, localEye, localNormal;
varying vec4 screenPoint;
varying float screenScale;
uniform mat3 normalMatrix;
uniform mat4 projectionMatrix;
uniform sampler2D behind;
uniform vec4 planes[20];
uniform int count;
uniform vec3 tint;
uniform float breath, strike, time, formA, formB, mixT, writing, writeUpTo;
const float PI = 3.14159265;

float hash(vec2 p) { return fract(sin(dot(p, vec2(127.1, 311.7))) * 43758.5453); }

// Forms: 0 its own solid, 1 globe, 2 page, 3 solid with an orbiting ring.
float sdSolid(vec3 p) {
  float d = -1e3;
  for (int i = 0; i < 20; i++) { if (i >= count) break; d = max(d, dot(planes[i].xyz, p) - planes[i].w); }
  return d;
}
float sdGlobe(vec3 p) { return length(p) - .84; }
float sdPage(vec3 p) {
  vec3 q = abs(p) - vec3(.6, .8, .045);
  return length(max(q, 0.)) + min(max(q.x, max(q.y, q.z)), 0.) - .03;
}
float sdRing(vec3 p) {
  float a = time * 1.7;
  p.xz = mat2(cos(a), -sin(a), sin(a), cos(a)) * p.xz;
  p.yz = mat2(cos(.9), -sin(.9), sin(.9), cos(.9)) * p.yz;
  return length(vec2(length(p.xz) - 1.08, p.y)) - .022;
}
float form(float f, vec3 p) {
  if (f < .5) return sdSolid(p);
  if (f < 1.5) return sdGlobe(p);
  if (f < 2.5) return sdPage(p);
  return min(sdSolid(p * 1.08) / 1.08, sdRing(p));
}
float scene(vec3 p) {
  float d = mix(form(formA, p), form(formB, p), mixT);
  d += sin(PI * mixT) * .035 * sin(9. * p.x + time * 7.) * sin(8. * p.y - time * 5.) * sin(7. * p.z + time * 6.);
  return d;
}
vec3 normalAt(vec3 p) {
  const vec2 k = vec2(1., -1.) * .0015;
  return normalize(k.xyy * scene(p + k.xyy) + k.yyx * scene(p + k.yyx) + k.yxy * scene(p + k.yxy) + k.xxx * scene(p + k.xxx));
}
float share(float f) { return (abs(formA - f) < .5 ? 1. - mixT : 0.) + (abs(formB - f) < .5 ? mixT : 0.); }

// What's behind the body: the app's own starfield, sampled from the page under this canvas.
vec3 room(vec2 shift) {
  vec2 uv = .5 + .5 * screenPoint.xy / screenPoint.w;
  vec2 off = shift * min(1., screenScale * 3.) * vec2(projectionMatrix[0][0] / projectionMatrix[1][1], 1.);
  return vec3(texture2D(behind, uv + off * .973).r,
              texture2D(behind, uv + off).g,
              texture2D(behind, uv + off * 1.027).b);
}
float coreDistance(vec3 p, vec3 d, float travel) { return length(p + d * clamp(-dot(p, d), 0., travel)); }

float land(vec3 n) {
  float lat = asin(clamp(n.y, -1., 1.)), lon = atan(n.z, n.x);
  float v = sin(lon * 2. + 1.3) * cos(lat * 3.) + .55 * sin(lon * 5. - lat * 4. + 2.) + .35 * sin(lat * 9. + lon * 3.)
          + .2 * sin(lon * 13. + lat * 11.);
  return smoothstep(.62, .78, v) * (1. - smoothstep(1.2, 1.5, abs(lat)));
}
float grid(vec3 n) {
  float lat = asin(clamp(n.y, -1., 1.)), lon = atan(n.z, n.x);
  float a = abs(fract(lat / PI * 6. + .5) - .5), b = abs(fract(lon / PI * 6.) - .5);
  return smoothstep(.02, .0, min(a, b) * cos(lat) * 1.2);
}
float pageLines(vec3 p) {
  if (abs(p.x) > .5 || abs(p.y) > .7) return 0.;
  // Lines stay still while reading, so the page does not flicker as they scroll.
  float y = p.y * 9.;
  float row = floor(y);
  float on = step(abs(fract(y) - .5), .16) * step(p.x, -.5 + .35 + .6 * hash(vec2(row, 3.)));
  if (writing > .5) on *= step(-p.y * 9., writeUpTo * 13. - 6.5);
  // While reading, a soft band of light passes down the still lines.
  float sweep = writing > .5 ? 0. : exp(-pow((p.y - (.8 - fract(time * .28) * 1.7)) * 7., 2.));
  return on * (.45 + .4 * hash(vec2(row, 9.)) + .9 * sweep);
}

#ifdef FILM_SOLID
// Clip a ray to the convex glass body. The opening shot stays in this
// shape, so even grazing rays need just one pass over the face planes.
vec2 filmInterval(vec3 origin, vec3 dir) {
  float nearT = 0., farT = 4.;
  for (int i = 0; i < 20; i++) {
    if (i >= count) break;
    float denom = dot(planes[i].xyz, dir);
    float gap = planes[i].w - dot(planes[i].xyz, origin);
    if (abs(denom) < .000001) {
      if (gap < 0.) return vec2(1., -1.);
    } else if (denom < 0.) nearT = max(nearT, gap / denom);
    else farT = min(farT, gap / denom);
    if (nearT > farT) break;
  }
  return vec2(nearT, farT);
}
#endif

void main() {
  vec3 ray = normalize(localPoint - localEye);
  // Find the surface inside the stand-in sphere; outside the body, show nothing.
  float t = 0., hit = -1.;
  #ifdef FILM_SOLID
  bool crystal = formA == 0. && formB == 0.;
  if (crystal) {
    vec2 interval = filmInterval(localPoint, ray);
    if (interval.x > interval.y) discard;
    hit = interval.x;
  } else
  #endif
  for (int i = 0; i < 80; i++) {
    float d = scene(localPoint + ray * t);
    if (d < .0015) { hit = t; break; }
    t += d * .85;
    if (t > 3.) break;
  }
  if (hit < 0.) discard;
  vec3 p = localPoint + ray * hit;
  vec3 normal = normalAt(p);
  float edge = 0., solid = share(0.) + share(3.);
  if (solid > 0.) {
    float w = 0.;
    for (int i = 0; i < 20; i++) { if (i >= count) break; w += exp(-max(0., planes[i].w - dot(planes[i].xyz, p)) * 56.); }
    edge = clamp(w - 1., 0., 1.) * solid;
  }
  // From here on: the world's optics.
  float fresnel = pow(1. - clamp(-dot(ray, normal), 0., 1.), 4.);
  const float ior = 1.24;
  vec3 inside = refract(ray, normal, 1. / ior);
  float travel = .02;
  vec3 q = p + inside * .02;
  #ifdef FILM_SOLID
  if (crystal) {
    travel = max(0., filmInterval(p, inside).y);
    q = p + inside * travel;
  } else
  #endif
  for (int i = 0; i < 40; i++) {
    float d = -scene(q);
    if (d < .0015) break;
    q += inside * d * .9;
    travel += d * .9;
  }
  vec3 rear = normalAt(q);
  vec3 outgoing = refract(inside, -rear, ior);
  bool trapped = dot(outgoing, outgoing) < .01;
  vec3 bounce = reflect(inside, rear);
  if (trapped) outgoing = bounce;
  vec3 bend = normalize(normalMatrix * outgoing) - normalize(normalMatrix * ray);
  vec2 shift = .24 * bend.xy + .12 * travel * (normalMatrix * (inside - ray)).xy;
  vec3 transmission = room(shift) * exp(-travel * vec3(1.14, .97, .86));
  vec3 reflected = normalize(normalMatrix * reflect(ray, normal));
  float strip = dot(reflected, normalize(vec3(-.57, .75, .34)));
  float softbox = smoothstep(.64, .99, strip) * .125 + .04 * pow(abs(reflected.y), 12.);
  vec3 surface = room(.39 * reflected.xy) * (.28 + fresnel) + vec3(softbox + .065 * fresnel);
  float r = coreDistance(p, inside, travel);
  float blur = .075 + .055 * travel + .04 * fresnel;
  float center = exp(-r * r / (blur * blur));
  float radial = length(cross(p, ray));
  #ifndef FILM_SOLID
  // Retain the emitter when a rotating facet bends its image off center.
  center = max(center, .90 * exp(-radial * radial / .0225));
  #endif
  float scatter = exp(-4.2 * radial);
  float caustic = exp(-coreDistance(q, bounce, 1.) * 5.) * (trapped ? .67 : .18);
  float light = breath + .74 * strike;
  float spill = (.24 + .3 * strike) * sqrt(edge) + .095 * fresnel;
  vec3 inner = tint * light * (.54 * scatter + .42 * exp(-3.6 * r) + .83 * center + caustic + spill);
  vec3 n = normalize(p);
  inner += tint * light * share(1.) * (.42 * land(n) + .22 * grid(n));
  inner += vec3(.9, .95, 1.) * light * share(2.) * pageLines(p) * .8;
  vec3 lit = transmission + surface + inner;
  lit += vec3(.14 * center + .16 * edge * edge) * light;
  gl_FragColor = vec4(lit, 1.);
  #include <colorspace_fragment>
}`;

// Its glow over the page: light outside the body counts as coverage, so the bloom spills
// onto whatever is behind the canvas instead of sitting in a box.
const GLOW_ALPHA = {
  uniforms: { tDiffuse: { value: null } },
  vertexShader: "varying vec2 vUv; void main() { vUv = uv; gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.); }",
  fragmentShader: `uniform sampler2D tDiffuse; varying vec2 vUv;
    void main() {
      #ifdef FILM_RESOLVE
      // Integrate the ray-traced silhouette before CSS compositing. Ordinary
      // mesh MSAA cannot see the edge inside the sphere where rays miss.
      vec2 d = .78 / vec2(textureSize(tDiffuse, 0));
      vec4 c = .25 * (texture2D(tDiffuse, vUv + d) + texture2D(tDiffuse, vUv - d)
                     + texture2D(tDiffuse, vUv + vec2(d.x,-d.y))
                     + texture2D(tDiffuse, vUv + vec2(-d.x,d.y)));
      #else
      vec4 c = texture2D(tDiffuse, vUv);
      #endif
      // The glow fades out before the canvas edge, so no square ever shows.
      float fade = 1. - smoothstep(.3, .5, length(vUv - .5));
      vec3 rgb = c.rgb * mix(fade, 1., c.a);
      gl_FragColor = vec4(rgb, max(c.a, max(rgb.r, max(rgb.g, rgb.b))));
    }`,
};

// What each activity looks like: 0 its own solid, 1 globe, 2 page, 3 solid with a ring.
const FORMS = { idle: 0, thinking: 0, waiting: 0, memory: 0, asleep: 0, waking: 0, web: 1, read: 2, write: 2, command: 3 };
// A form shows at least this long, so a quick step doesn't flicker.
const HOLD = 1.2;
// A globe leans like the Earth (23.4°) and turns only around its own axis.
const TILT = new THREE.Quaternion().setFromEuler(new THREE.Euler(0.18, 0, (-23.4 * Math.PI) / 180));
const AXIS = new THREE.Vector3(0, 1, 0);

/**
 * Start the chat twyn on `canvas`. `words` is the floating text above it (twynWords in
 * glass.js). Returns the same controls as the lightweight glass, plus activity(kind, text).
 */
export function character(canvas, { shape = "icosahedron", color = "#9fe0ff", words, wake, film = false } = {}) {
  const renderer = new THREE.WebGLRenderer({ canvas, antialias: true, alpha: true,
    premultipliedAlpha: true, preserveDrawingBuffer: !film, failIfMajorPerformanceCaveat: true });
  renderer.setPixelRatio(film ? 1 : Math.min(devicePixelRatio || 1, 1.6));
  renderer.setClearColor(0x000000, 0);
  const scene = new THREE.Scene();
  const camera = new THREE.PerspectiveCamera(36, 1, 0.1, 100);
  camera.position.set(0, 0, 4.9);

  // The page behind the canvas (the app's starfield), copied in each frame for the glass to bend.
  const stars = film ? null : document.getElementById("stars");
  const copy = document.createElement("canvas");
  const copyCtx = copy.getContext("2d");
  const behind = new THREE.CanvasTexture(copy);
  behind.colorSpace = THREE.SRGBColorSpace;
  // The film's halo is fixed relative to the body. Upload it once, avoiding
  // a full canvas readback and texture upload on every frame.
  if (film) {
    copy.width = copy.height = 512;
    copyCtx.fillStyle = "#000";
    copyCtx.fillRect(0,0,512,512);
    copyCtx.scale(1,.58/.68);
    const halo = copyCtx.createRadialGradient(256,300,0,256,300,348);
    halo.addColorStop(0,"#102230");
    halo.addColorStop(1,"transparent");
    copyCtx.fillStyle = halo;
    copyCtx.fillRect(0,0,512,601);
  }
  function sampleBehind() {
    const w = Math.max(1, Math.round(canvas.clientWidth)), h = Math.max(1, Math.round(canvas.clientHeight));
    if (copy.width !== w || copy.height !== h) { copy.width = w; copy.height = h; }
    copyCtx.fillStyle = "#000";
    copyCtx.fillRect(0, 0, w, h);
    if (stars?.width) {
      const r = canvas.getBoundingClientRect(), k = stars.width / Math.max(1, stars.clientWidth);
      copyCtx.drawImage(stars, r.left * k, r.top * k, r.width * k, r.height * k, 0, 0, w, h);
    }
    behind.needsUpdate = true;
  }

  const planes = facePlanes(shape).map((p) => new THREE.Vector4(...p));
  const count = planes.length;
  while (planes.length < 20) planes.push(new THREE.Vector4());
  const uniforms = {
    tint: { value: new THREE.Color(color) }, planes: { value: planes }, count: { value: count },
    behind: { value: behind }, bodyRadius: { value: 1 },
    breath: { value: 0.78 }, strike: { value: 0 }, time: { value: 0 },
    formA: { value: 0 }, formB: { value: 0 }, mixT: { value: 1 }, writing: { value: 0 }, writeUpTo: { value: 0 },
  };
  const material = new THREE.MeshPhysicalMaterial();
  material.onBeforeCompile = (shader) => {
    Object.assign(shader.uniforms, uniforms);
    shader.vertexShader = glassVertex;
    shader.fragmentShader = film ? "#define FILM_SOLID\n" + FRAG : FRAG;
  };
  // A stand-in sphere big enough for every form; the shader finds the real surface inside it.
  const body = new THREE.Mesh(new THREE.SphereGeometry(1.42, 48, 24), material);
  scene.add(body);

  const composer = new EffectComposer(renderer);
  composer.addPass(new RenderPass(scene, camera));
  const bloom = new UnrealBloomPass(new THREE.Vector2(256, 256), 0.55, 0.45, 0.62);
  composer.addPass(bloom);
  composer.addPass(new OutputPass());
  const resolve = new ShaderPass(GLOW_ALPHA);
  if (film) resolve.material.defines.FILM_RESOLVE = 1;
  composer.addPass(resolve);

  let width = 0, height = 0;
  function resize() {
    const w = film ? canvas.width : canvas.clientWidth, h = film ? canvas.height : canvas.clientHeight;
    if (!w || !h || (w === width && h === height)) return;
    width = w;
    height = h;
    renderer.setSize(w, h, false);
    const samples = film ? 2 : 1;
    composer.setSize(w * samples, h * samples);
    camera.aspect = w / h;
    camera.updateProjectionMatrix();
  }
  if (film) resize();

  // ── What it's doing → its form and the words above it ───────────────────────
  const state = { kind: "idle", formA: 0, formB: 0, t: 1, since: 0, writeUpTo: 0, flash: 0, voice: 0 };
  // Activities waiting to show. A tool's form always shows, however quick the tool was, and
  // a change away from a tool's form waits until it has shown for HOLD seconds.
  const queue = [];
  const pose = { face: 0, globe: 0, axis: 0 };

  function apply(now) {
    while (queue.length) {
      const q = queue[0], target = FORMS[q.kind] ?? 0;
      const showingTool = state.formB !== 0 && now - state.since < HOLD;
      if (showingTool && target !== state.formB) return;
      queue.shift();
      words?.say(q.text);
      if (q.kind === "memory") state.flash = 1;
      if (q.kind === "write") state.writeUpTo = 0;
      state.kind = q.kind;
      if (target !== state.formB) {
        state.formA = state.t > 0.5 ? state.formB : state.formA;
        state.formB = target;
        state.t = 0;
        state.since = now;
        return; // one change of form at a time
      }
    }
  }

  // Keep tool steps; of plain moments (thinking, idle…) only the latest matters.
  function enqueue(kind, text) {
    const last = queue.at(-1);
    if (last && !FORMS[last.kind] && !FORMS[kind]) queue.pop();
    queue.push({ kind, text });
  }

  const spin = new Spin({ base: .34, chat: true });
  const detach = film ? () => {} : grabbable(canvas, spin, () => { state.flash = 1; });

  const qSpin = new THREE.Quaternion(), qFace = new THREE.Quaternion(), qGlobe = new THREE.Quaternion();
  const qAxis = new THREE.Quaternion(), euler = new THREE.Euler();
  let last = performance.now();

  if (!film) renderer.setAnimationLoop((nowMs) => {
    // setSize clears the drawing buffer. Never do it in a ResizeObserver
    // after the frame was drawn, or shrink it to a pixel while in Settings.
    if (!canvas.clientWidth || !canvas.clientHeight) { last = nowMs; return; }
    resize();
    const now = nowMs / 1000, dt = Math.min(0.05, (nowMs - last) / 1000);
    last = nowMs;
    apply(now);
    if (state.t < 1) state.t = Math.min(1, state.t + dt / 0.65);
    const ease = state.t < 0.5 ? 2 * state.t * state.t : 1 - (-2 * state.t + 2) ** 2 / 2;
    wake?.step(dt);
    spin.step(dt, ({ thinking: .76, web: .42, command: .55 }[state.kind] ?? 0), wake?.energy);
    if (state.kind === "write") state.writeUpTo = Math.min(1, state.writeUpTo + dt * 0.35);
    state.flash *= Math.exp(-3 * dt);
    state.voice *= Math.exp(-4 * dt);

    // A page turns to face you along the shortest path; a globe leans and turns on its axis;
    // every other form tumbles (and can be grabbed and thrown).
    const form = FORMS[state.kind] ?? 0;
    pose.face += ((form === 2 ? 1 : 0) - pose.face) * (1 - Math.exp(-5 * dt));
    pose.globe += ((form === 1 ? 1 : 0) - pose.globe) * (1 - Math.exp(-4 * dt));
    // Constrain the shared rotation to the globe's axis.
    pose.axis = spin.yaw;
    qSpin.setFromEuler(euler.set(spin.pitch, spin.yaw, 0, "YXZ"));
    qFace.setFromEuler(euler.set(0.1, Math.sin(now * 0.6) * 0.22, 0, "YXZ"));
    qGlobe.copy(TILT).multiply(qAxis.setFromAxisAngle(AXIS, pose.axis));
    body.quaternion.copy(qSpin).slerp(qFace, pose.face).slerp(qGlobe, pose.globe);

    const thinking = state.kind === "thinking";
    const dim = state.kind === "waiting" ? 0.55 : 1;
    uniforms.time.value = now;
    uniforms.breath.value = (wake?.light ?? 1) * dim * (0.78 + (thinking ? 0.25 : 0.12) * Math.sin(now * (thinking ? 4.2 : 1.6)));
    uniforms.strike.value = Math.min(1, state.flash + state.voice * 0.35);
    uniforms.formA.value = state.formA;
    uniforms.formB.value = state.formB;
    uniforms.mixT.value = ease;
    uniforms.writing.value = state.kind === "write" ? 1 : 0;
    uniforms.writeUpTo.value = state.writeUpTo;
    bloom.strength = 0.55 + 0.5 * state.flash;
    mirrorPose(spin,body.quaternion,now,uniforms.breath.value,uniforms.strike.value,
      state.formA,state.formB,ease,state.kind==="write"?state.writeUpTo:-1);
    sampleBehind();
    composer.render();

  });

  return {
    resizeFilm(side) {
      if (!film || side === canvas.width) return;
      canvas.width = canvas.height = side;
      resize();
    },
    // An offline shot is seekable. Its pose, morph, highlights and refracted
    // backdrop depend only on this frame, never on the agent or wall clock.
    frame(seconds, from, to, mix, flash) {
      if (!film) return;
      const yaw = seconds * .68;
      qSpin.setFromEuler(euler.set(.31 + .22*Math.sin(seconds), yaw, .17, "YXZ"));
      qGlobe.copy(TILT).multiply(qAxis.setFromAxisAngle(AXIS, yaw));
      qFace.setFromEuler(euler.set(.08, .17*Math.sin(seconds), 0));
      const poseFor = form => form === 1 ? qGlobe : form === 2 ? qFace : qSpin;
      body.quaternion.copy(poseFor(from)).slerp(poseFor(to), mix);
      uniforms.time.value = seconds;
      uniforms.breath.value = .83 + .12*Math.sin(seconds*1.6);
      uniforms.formA.value = from;
      uniforms.formB.value = to;
      uniforms.mixT.value = mix;
      uniforms.strike.value = flash;
      composer.render();
    },
    activity(kind, text = "") { enqueue(kind, text); },
    syncSpin(data) { syncSpin(spin,data); },
    strike() { state.flash = 1; },
    speak() { state.voice = 1; },
    busy() {},
    stop() {
      detach();
      renderer.setAnimationLoop(null);
      body.geometry.dispose();
      material.dispose();
      behind.dispose();
      composer.dispose();
      renderer.dispose();
      renderer.forceContextLoss();
    },
  };
}

window.twynCharacter = character;
window.dispatchEvent(new Event("twyn-character-ready"));
