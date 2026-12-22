"use strict";

// Each available app supplies a local status check and explicit user actions.
// Entries without a check are previews only: no discovery or network requests.
const integrations = [
  { name: "Worldpapers", check: worldpapersStatus },
  { name: "twyn.chat", description: "A social world for you and your twyn." },
  { name: "DeCloud", description: "Connect Twyn to your self-hosted home server." },
];

async function worldpapersStatus() {
  const info = await invoke("scene");
  const actions = [];
  let description;
  if (info.runtime && info.world) {
    description = info.enabled
      ? "Connected. Drag your twyn to move it. Tap to chat or switch between this chat and the HUD conversation."
      : "Put your twyn on the active worldpaper. The desktop chat can show recent messages to anyone looking at your screen.";
    actions.push([info.enabled ? "Show desktop" : info.link ? "Connect and place" : "Place Twyn",
      () => invoke("set_world", { enable: true })]);
  } else if (!info.installed) {
    description = "Place Twyn on an interactive wallpaper. Requires Worldpapers on Linux with Cinnamon. No public installer yet.";
  } else {
    description = info.runtime ? "Apply a scanned world, then return here to place Twyn."
      : "Install the Twyn desklet in Worldpapers for Cinnamon first.";
    if (!info.lockdown) actions.push(["Open Worldpapers", () => invoke("open_worldpapers")]);
  }
  if (info.enabled) actions.push(["Disconnect", () => invoke("set_world", { enable: false })]);
  return { description, actions };
}

let checkId = 0;
async function refreshIntegrations(panel, locked) {
  const id = ++checkId;
  const rows = await Promise.all(integrations.map(async app => {
    if (!app.check) return settingRow(app.name, app.description, h("span", {class:"soon"}, "Coming soon"));
    if (locked && app.check !== worldpapersStatus) return settingRow(app.name, "Paused in Lockdown.");
    let info;
    try { info = await app.check(); }
    catch {
      return settingRow(app.name, "Couldn’t check this app.", h("button", {
        onclick: () => refreshIntegrations(panel, locked)
      }, "Retry"));
    }
    const controls = (info.actions || []).map(([label, run]) => h("button", {
      onclick: async () => {
        if (id !== checkId) return;
        controls.forEach(b => b.disabled = true);
        try { await run(); }
        catch (e) { toast(String(e)); }
        finally { if (id === checkId) refreshIntegrations(panel, locked); }
      },
    }, label));
    return settingRow(app.name, info.description, ...controls);
  }));
  if (id === checkId && panel.isConnected && panel.getAttribute("aria-label") === "Integrations")
    panel.replaceChildren(...rows);
}

window.addEventListener("focus", () => {
  const panel = $('.settings-panel[aria-label="Integrations"]');
  if (panel && state.page === "settings") refreshIntegrations(panel, state.boot.lockdown);
});

async function startCompanion() {
  try {
    const {description, actions = []} = await worldpapersStatus();
    const run = await choices("Twyn in Worldpapers", description, actions);
    if (run) await run();
  } catch (e) { toast(String(e)); }
}

invoke("scene").then(info=>{
  if(!info.preview)return;
  const canvas=h("canvas",{width:70,height:80});
  // TEST only. Show which stage reached the webview without reading, logging
  // or forwarding any key, clipboard contents or field value.
  const inputStage=h("span",{class:"input-stage"});
  document.body.append(h("div",{id:"test"},canvas,h("b",{},"TESTING"),inputStage));
  for(const [event,label] of [["focusin","Focused"],["keydown","Key received"],
    ["compositionstart","Composing"],["input","Text edited"],["focusout",""]]){
    document.addEventListener(event,e=>{
      if(e.target.matches?.("#message,.history-search input")) inputStage.textContent=label;
    },true);
  }
  const c=canvas.getContext("2d");
  function dance(ms){
    const t=ms/260,s=Math.sin(t),b=Math.cos(t);
    c.clearRect(0,0,70,80);
    c.strokeStyle="#b5eeff";c.lineWidth=4;c.lineCap="round";
    function point(x,y,z=0){
      const k=110/(110+x*s+z*b);
      return [35+k*(x*b-z*s),39+k*(y+3*s*s)];
    }
    function line(...points){
      c.beginPath();
      for(const p of points)c.lineTo(...point(...p));
      c.stroke();
    }
    c.beginPath();c.arc(...point(0,-23),6,0,Math.PI*2);c.stroke();
    line([0,-15],[0,6]);
    for(const i of [-1,1]){
      line([0,-11],[12*i,-7+8*s*i],[18*i,-15+14*s*i,5]);
      line([0,6],[8*i,16+5*s*i,6],[12*i,27+5*s*i]);
    }
    requestAnimationFrame(dance);
  }
  requestAnimationFrame(dance);
});
