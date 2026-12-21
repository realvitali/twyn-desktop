// Twyn's sound: a spaceship ambience looping softly behind everything, and a sound when you
// touch your twyn. All of it can be turned down or off in Settings → Sound.
"use strict";

const sound = (() => {
  const PREFS = "sound";
  const prefs = { ambience: true, touch: true, volume: 0.7 };
  try { Object.assign(prefs, JSON.parse(localStorage.getItem(PREFS) || "{}")); } catch {}

  const AMBIENCE_LEVEL = 0.45; // under everything, never in the way
  const TOUCH_LEVEL = 0.6;
  const SEAM = 1.2;            // seconds of the loop's end blended into its start
  const MAX_VOICES = 4;

  let ctx = null, master, ambienceBus, touchBus;
  let ambienceBuffer = null, touchBuffer = null, ambienceSource = null;
  const voices = [];
  let lastTouch = 0, streak = 0;

  /** A copy of `buffer` that loops without a seam: its last moments fade into its first. */
  function seamless(buffer) {
    const fade = Math.min(Math.floor(SEAM * buffer.sampleRate), Math.floor(buffer.length / 4));
    const length = buffer.length - fade;
    const out = ctx.createBuffer(buffer.numberOfChannels, length, buffer.sampleRate);
    for (let c = 0; c < buffer.numberOfChannels; c++) {
      const src = buffer.getChannelData(c), dst = out.getChannelData(c);
      dst.set(src.subarray(0, length));
      for (let i = 0; i < fade; i++) {
        // Equal-power, so the blend never dips in loudness.
        const t = i / fade;
        dst[i] = src[i] * Math.sin((t * Math.PI) / 2) + src[length + i] * Math.cos((t * Math.PI) / 2);
      }
    }
    return out;
  }

  async function load(url) {
    const data = await (await fetch(url)).arrayBuffer();
    return ctx.decodeAudioData(data);
  }

  /** Audio starts on the first click or key press (browsers require one). */
  const report = (what) => window.__TAURI__?.core.invoke("ui_log", { message: `sound: ${what}` }).catch(() => {});

  async function start() {
    if (ctx) return;
    const Context = window.AudioContext || window.webkitAudioContext;
    if (!Context) return report("this window has no Web Audio");
    ctx = new Context();
    master = ctx.createGain();
    master.gain.value = prefs.volume;
    master.connect(ctx.destination);
    ambienceBus = ctx.createGain();
    ambienceBus.gain.value = 0;
    ambienceBus.connect(master);
    touchBus = ctx.createGain();
    touchBus.gain.value = TOUCH_LEVEL;
    touchBus.connect(master);
    try {
      [ambienceBuffer, touchBuffer] = await Promise.all([load("sounds/ambience.mp3"), load("sounds/touch.wav")]);
      ambienceBuffer = seamless(ambienceBuffer);
    } catch (e) {
      report(`couldn't load: ${e}`);
      return;
    }
    if (ctx.state !== "running") await ctx.resume().catch((e) => report(`couldn't start audio: ${e}`));
    report(`ready (${ctx.state}, ${ctx.sampleRate} Hz)`);
    if (prefs.ambience) ambienceOn();
  }

  function ambienceOn() {
    if (!ctx || !ambienceBuffer || ambienceSource) return;
    ambienceSource = ctx.createBufferSource();
    ambienceSource.buffer = ambienceBuffer;
    ambienceSource.loop = true;
    ambienceSource.connect(ambienceBus);
    ambienceSource.start();
    const now = ctx.currentTime;
    ambienceBus.gain.cancelScheduledValues(now);
    ambienceBus.gain.setValueAtTime(ambienceBus.gain.value, now);
    ambienceBus.gain.linearRampToValueAtTime(AMBIENCE_LEVEL, now + 3);
  }

  function ambienceOff() {
    if (!ctx || !ambienceSource) return;
    const source = ambienceSource, now = ctx.currentTime;
    ambienceSource = null;
    ambienceBus.gain.cancelScheduledValues(now);
    ambienceBus.gain.setValueAtTime(ambienceBus.gain.value, now);
    ambienceBus.gain.linearRampToValueAtTime(0, now + 0.8);
    source.stop(now + 0.85);
  }

  /**
   * The touch sound. Every tap gets its own voice, so a quick tap never restarts the last
   * one. Each is a little different (pitch, loudness, where it sits left to right); in a
   * fast run of taps the earlier ones dip so they blend instead of piling up.
   */
  function touch(x = window.innerWidth / 2) {
    if (!ctx || !touchBuffer || !prefs.touch) return;
    if (ctx.state === "suspended") ctx.resume();
    const now = ctx.currentTime;
    const gap = now - lastTouch;
    lastTouch = now;
    streak = gap < 0.35 ? Math.min(streak + 1, 6) : 0;

    // Earlier voices make room.
    for (const v of voices) {
      v.gain.gain.cancelScheduledValues(now);
      v.gain.gain.setValueAtTime(v.gain.gain.value, now);
      v.gain.gain.linearRampToValueAtTime(v.gain.gain.value * (gap < 0.15 ? 0.45 : 0.7), now + 0.06);
    }
    // Too many at once: the oldest fades out quickly rather than being cut.
    while (voices.length >= MAX_VOICES) {
      const old = voices.shift();
      old.gain.gain.cancelScheduledValues(now);
      old.gain.gain.setValueAtTime(old.gain.gain.value, now);
      old.gain.gain.linearRampToValueAtTime(0, now + 0.04);
      old.source.stop(now + 0.05);
    }

    const source = ctx.createBufferSource();
    source.buffer = touchBuffer;
    // A slightly different note each time, rising a touch through a quick run.
    source.playbackRate.value = (0.97 + Math.random() * 0.06) * (1 + streak * 0.005);
    const gain = ctx.createGain();
    // Softer when taps come fast, so a flurry stays pleasant.
    const level = (0.75 + Math.random() * 0.25) * (gap < 0.15 ? 0.7 : 1);
    gain.gain.setValueAtTime(0, now);
    gain.gain.linearRampToValueAtTime(level, now + 0.004); // no click at the start
    const pan = ctx.createStereoPanner ? ctx.createStereoPanner() : null;
    if (pan) {
      pan.pan.value = Math.max(-1, Math.min(1, (x / window.innerWidth) * 2 - 1)) * 0.4;
      source.connect(gain).connect(pan).connect(touchBus);
    } else {
      source.connect(gain).connect(touchBus);
    }
    const voice = { source, gain };
    voices.push(voice);
    source.onended = () => {
      const i = voices.indexOf(voice);
      if (i >= 0) voices.splice(i, 1);
    };
    source.start(now);
  }

  function save() {
    try { localStorage.setItem(PREFS, JSON.stringify(prefs)); } catch {}
  }

  // Start on the first interaction; the touch that starts audio still makes its sound.
  const first = () => start();
  window.addEventListener("pointerdown", first, { once: true, capture: true });
  window.addEventListener("keydown", first, { once: true, capture: true });
  document.addEventListener("twyn-touch", (e) => touch(e.detail?.x));
  // Rest while Twyn is out of sight.
  document.addEventListener("visibilitychange", () => {
    if (!ctx) return;
    if (document.hidden) ctx.suspend();
    else ctx.resume();
  });

  return {
    prefs,
    setAmbience(on) { prefs.ambience = on; save(); on ? ambienceOn() : ambienceOff(); },
    setTouch(on) { prefs.touch = on; save(); },
    setVolume(v) {
      prefs.volume = Math.max(0, Math.min(1, v));
      save();
      if (ctx) master.gain.setTargetAtTime(prefs.volume, ctx.currentTime, 0.05);
    },
  };
})();
