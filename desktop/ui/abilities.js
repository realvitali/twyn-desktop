"use strict";

const essentials = [
  ["web_search","Web search","search","web","Find information online"],
  ["fetch_url","Web reading","page","page","Open a web page"],
  ["read_file","File reading","read","read","Open files and folders"],
  ["write_file","File editing","write","write","Save or replace a file"],
  ["run_command","Terminal","command","command","Run commands on your computer"],
  ["remember","Memory","memory","memory","Save new preferences to Me"],
  ["schedule","Routines","clock","routine","Create new scheduled tasks"],
];
let abilityPreview;
function previewAbility(tool) {
  if (state.running || state.page!=="chat" || drawer.dataset.tab!=="abilities") return;
  clearTimeout(abilityPreview);
  const [kind,words]=toolActivity({tool});
  state.body?.activity(kind,`Preview · ${words}`);
  const name=essentials.find(row=>row[3]===tool)?.[0];
  if(name)invoke("preview_ability",{name}).catch(()=>{});
  abilityPreview=setTimeout(()=>state.body?.activity(...(state.doing||"idle\n").split("\n")),2200);
}

async function changeAbility(name,mode) {
  try {
    if (mode==="automatic" && ["run_command","write_file"].includes(name) && $("#auto-mark").hidden) {
      if (await confirmDialog("Safe mode is on","Review Settings → Access → Permissions before allowing commands or file changes without asking.","Open Settings")) {
        openDrawer(""); openPage("settings","Access");
      }
      return;
    }
    await invoke("change_ability",{name,mode});
  } catch(e) { toast(String(e)); }
  finally { await renderAbilities(); }
}

async function changeSkill(action,value) {
  try { await invoke("change_skill",{action,value}); await renderAbilities(); }
  catch (e) { toast(String(e)); }
}

async function renderAbilities() {
  const {rules,skills,blocked=[],auto}=await invoke("abilities");
  const grid=h("div",{class:"powers"});
  for (const [name,title,icon,tool,hint] of essentials) {
    const paused=blocked.includes(name);
    const on=!paused && rules[name]!=="off";
    const button=h("button",{title:hint,"aria-pressed":String(on),
      onclick:()=>{previewAbility(tool);changeAbility(name,on?"off":"ask");}},
      toolIcon(icon),title);
    let timer;
    const card=h("div",{class:on?"power on":"power"},button);
    const select=h("select",{"aria-label":`${title} permission`,onchange:e=>changeAbility(name,e.target.value)},
      h("option",{value:"off"},"Off"),h("option",{value:"ask"},"Ask first"),
      name!=="schedule" && h("option",{value:"automatic"},"Automatic"));
    select.value=paused?"off":rules[name];
    if (paused) {
      button.disabled=select.disabled=true;
      button.title=select.title="Paused in Lockdown";
    } else {
      card.onpointerenter=()=>{timer=setTimeout(()=>previewAbility(tool),250);};
      card.onpointerleave=()=>clearTimeout(timer);
    }
    card.append(select);
    grid.append(card);
  }
  const file=h("input",{type:"file",accept:".md",hidden:true});
  file.onchange=async()=>{
    const selected=file.files[0];
    if (!selected) return;
    if (selected.size>8192) return toast("Choose a SKILL.md under 8 KB.");
    await changeSkill("import",await selected.text());
  };
  const custom=skills.map(s=>{
    const use=()=>{openDrawer("");show("chat");const box=$("#message");box.value=`/skill ${s.name} ${box.value}`;grow();saveDraft();box.focus();};
    return h("details",{},h("summary",{},s.name,s.enabled?" · on":" · off"),
      h("p",{},s.description),h("pre",{},s.text),
      h("button",{onclick:()=>changeSkill(s.enabled?"off":"on",s.name)},s.enabled?"Turn off":"Turn on"),
      s.enabled && h("button",{onclick:use},"Use"),
      h("button",{onclick:async()=>{if(await confirmDialog(`Remove ${s.name}?`,"The original file stays on your computer.","Remove"))changeSkill("remove",s.name);}},"Remove"));
  });
  $("#abilities").replaceChildren(...[h("b",{},"Essentials"),
    h("p",{class:"note"},"Tap to switch off or restore Ask first. Hover to preview. The menus show what’s allowed now."),grid,
    !blocked.length && h("p",{class:"note"},auto
      ? "Automatic allows ordinary actions without approval. Ask first still applies where selected. New routines always need approval."
      : "Safe mode requires approval for enabled Terminal and File editing actions. New routines always need approval."),
    h("p",{class:"note"},blocked.length?"Lockdown pauses these tools and all routines. Your saved permissions are unchanged.":"Sensitive actions still ask. Memory controls new facts. Existing memories and schedules stay active."),
    !blocked.length && h("p",{class:"note"},"Terminal commands can also access files and the internet. Turn off Terminal to restrict those paths."),
    h("h3",{},"My skills"),h("p",{class:"note"},"Import a text-only SKILL.md. Review it, turn it on and choose Use. It gets only your request, without other tools."),custom,file,
    h("button",{onclick:()=>file.click()},"＋ Add ability")].filter(Boolean));
}

// A single choice at a time. Keep the existing model until the user decides.
function choices(title,description,items) {
  return new Promise(resolve=>{
    const dialog=h("dialog",{class:"choice glass"},h("h2",{},title),h("p",{},description));
    const done=value=>{dialog.close();dialog.remove();resolve(value);};
    for(const [label,value] of items) dialog.append(h("button",{onclick:()=>done(value)},label));
    dialog.append(h("button",{class:"icon",onclick:()=>done(null)},"Cancel"));
    dialog.oncancel=e=>{e.preventDefault();done(null);};
    document.body.append(dialog);
    dialog.showModal();
  });
}

async function checkCapacity(model) {
  const info=await invoke("capacity",{id:model.id});
  if(!info.message)return model;
  const options=[];
  if(info.served)options.push([`Use ${info.served.label} already running`,"served"]);
  if(info.pause)options.push(["Pause TabbyAPI…","pause"]);
  options.push(["Choose another model","models"]);
  if(!info.blocked)options.push(["Continue with less speed","continue"]);
  const pick=await choices(info.slow?"This model may be slow":"Make room for your twyn",info.message,options);
  if(pick==="served")return {...info.served,installed:true};
  if(pick==="continue")return model;
  if(pick==="models") {
    if($("#app").hidden)pickManually();else openPage("models");
  }
  if(pick==="pause" && await choices("Pause TabbyAPI?","Other apps using this AI will be disconnected. Twyn will stop its wake-up service too and restart the services when you quit Twyn.",[["Pause and check again",true]])) {
    try {await invoke("pause_tabby",{id:model.id});return model;}
    catch(e){toast(String(e));}
  }
  return null;
}

async function setupProblem(reason) {
  const info=await invoke("network_servers").catch(()=>null);
  if(!["error","asleep"].includes(state.engine.status) || state.engine.error!==reason)return;
  const options=[["Choose a model","models"],["Try again","retry"]];
  if(info?.saved && info.urls.includes(info.saved) && reason.includes(info.saved))
    options.unshift(["Review saved server…","review"]);
  const pick=await choices("Your twyn couldn’t start",reason,options);
  if(pick==="review")await reviewServer(info.saved,info.warning);
  if(pick==="models")openPage("models");
  if(pick==="retry")await reconnect();
}
