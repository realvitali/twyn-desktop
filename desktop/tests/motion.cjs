const assert = require("node:assert/strict");
const vm = require("node:vm");
const fs = require("node:fs");
const context = vm.createContext({ reducedMotion: false, window: { addEventListener() {} } });
for (const script of ["spin", "glass"]) {
  vm.runInContext(fs.readFileSync(require.resolve(`../ui/${script}.js`), "utf8"), context);
}
const { Spin, WakeLight } = vm.runInContext("({Spin, WakeLight})", context);
{
  const fallback = vm.createContext({
    window: {addEventListener(){}, removeEventListener(){}},
    visuals: {lite:true}, reducedMotion:false,
  });
  vm.runInContext(fs.readFileSync(require.resolve("../ui/glass.js"), "utf8"), fallback);
  let attempts = 0, drawn;
  const fresh = {};
  const broken = {
    classList: {contains:()=>true},
    getContext() { attempts++; throw Error("Fixture WebGL failure"); },
    cloneNode:()=>fresh, replaceWith(node){ assert.equal(node, fresh); },
  };
  fallback.twynWords = () => ({remove(){}});
  fallback.animateGlass = canvas => { drawn = canvas; return {stop(){}}; };
  const body = fallback.glass(broken);
  assert.equal(attempts, 1);
  assert.equal(drawn, fresh);
  body.stop();
  const software = fallback.glass(broken, {software:true});
  assert.equal(attempts, 1);
  assert.equal(drawn, broken);
  software.stop();
}
{
  const lost = new EventTarget();
  const replacement = new EventTarget();
  const events = [];
  Object.assign(lost, {
    classList:{contains:()=>true}, cloneNode:()=>replacement,
    replaceWith:node=>assert.equal(node,replacement),
  });
  const test = vm.createContext({
    window:{ addEventListener(){}, removeEventListener(){},
      twynCharacter:()=>({stop(){events.push("stop")}, activity(){}}) },
    visuals:{lite:false}, reducedMotion:false,
  });
  vm.runInContext(fs.readFileSync(require.resolve("../ui/glass.js"), "utf8"), test);
  test.twynWords = () => ({say:t=>events.push(t), remove(){}});
  test.flatGlass = canvas => {
    assert.equal(canvas,replacement);
    events.push("fallback");
    return {stop(){}};
  };
  const body = test.glass(lost);
  body.activity("web","reading");
  lost.dispatchEvent(new Event("webglcontextlost"));
  lost.dispatchEvent(new Event("webglcontextlost"));
  assert.deepEqual(events,["stop","fallback","reading"]);
  body.stop();
}
{
  const spin = new Spin({chat:true});
  const {mirrorPose, syncSpin} = context;
  const frames=[];
  context.performance={now:()=>100};
  context.document={hidden:false};
  context.window.__TAURI__={core:{invoke:async (cmd,{frame})=>frames.push([cmd,...frame])}};
  syncSpin(spin,[1,2,3,4]);
  spin.grab();
  syncSpin(spin,[5,6,7,8]);
  assert.equal(spin.yaw,1);
  const paint=()=>mirrorPose(spin,{x:0,y:0,z:0,w:1},2,.7,.3,1,2,.45,-1);
  paint();
  assert.equal(frames.length,0);
  context.window.mirrorUntil=200;
  paint();paint();
  assert.deepEqual(frames,[["mirror_pose",0,0,0,1,2,.7,.3,1,2,.45,-1,1,2]]);
}
for (const hz of [30, 60, 120, 144]) {
  const spin = new Spin({ chat: true, base: .34 });
  spin.grab();
  for (let frame = 0; frame < hz; frame++) {
    const { yaw, pitch } = spin;
    spin.drag(500, 500, 100);
    spin.step(1 / hz);
    const speed = hz * Math.hypot(spin.yaw - yaw, spin.pitch - pitch);
    assert.ok(speed <= 2.401);
    if (!frame) assert.ok(speed < 1.1);
    if (frame === hz - 1) assert.ok(speed > 2);
  }
  spin.release(false, false);
  const yaw = spin.yaw;
  for (let i = 0; i < hz; i++) spin.step(1 / hz);
  assert.ok(spin.yaw - yaw > .65 && spin.yaw - yaw < 1.1);
  assert.ok(Math.hypot(spin.vx, spin.vy) < .44);

  const wake = new WakeLight();
  const advance = seconds => {
    for (let i = 0; i < seconds * hz; i++) wake.step(1 / hz);
  };
  assert.equal(wake.light, 0);
  wake.update({status:"loading"});
  advance(1);
  const initial = wake.light;
  advance(1);
  assert.ok(initial > .09 && wake.light >= initial);
  for (let i=0; i<hz*4; i++) {
    const previous = wake.light;
    wake.step(1/hz);
    assert.ok(wake.light >= previous, "loading should never blink off");
  }
  wake.update({status:"loading", stage:"Loading the model", percent:80});
  advance(3);
  assert.ok(wake.light > .57 && wake.light < .8);
  const progress = wake.progress;
  wake.update({status:"loading", percent:0});
  assert.equal(wake.progress, progress);
  wake.update({status:"ready"});
  advance(3);
  assert.ok(wake.light > .99 && wake.energy > .99);
  wake.update({status:"asleep"});
  advance(2);
  assert.equal(wake.energy, 0);
  assert.equal(wake.light, 0);
}
context.reducedMotion = true;
const still = new WakeLight();
still.update({ status:"loading", stage:"Waking TabbyAPI", percent:50 });
const value = still.light;
still.step(.5);
assert.equal(still.light, value);
still.update({ status:"ready" });
assert.equal(still.light, 1);
