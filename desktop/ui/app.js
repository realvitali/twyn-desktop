// Script errors are recorded in twyn.log for problem reports.
window.addEventListener("error", (e) => window.__TAURI__?.core.invoke("ui_log", { message: `${e.message} at ${e.filename}:${e.lineno}` }).catch(() => {}));
window.addEventListener("unhandledrejection", (e) => window.__TAURI__?.core.invoke("ui_log", { message: `unhandled: ${e.reason}` }).catch(() => {}));
// Twyn's window. Everything real happens in Rust (see desktop/src); this file shows it.
"use strict";

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const $ = (sel, el = document) => el.querySelector(sel);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const h = (tag, attrs = {}, ...kids) => {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (k === "class") el.className = v;
    else if (k.startsWith("on")) el.addEventListener(k.slice(2), v);
    else if (v !== false && v != null) el.setAttribute(k, v === true ? "" : v);
  }
  for (const kid of kids.flat(Infinity)) if (kid != null && kid !== false) el.append(kid);
  return el;
};

const state = {
  boot: null,
  chat: null, // the open chat: {id, title, turns: [[said, reply]]}
  running: false,
  turn: 0,
  live: null, // streamed prose and tool events stay separate
  pending: "", // what the user just sent, shown until the reply is saved
  engine: { status: "idle", stage: "", percent: null, error: "" },
  page: "chat",
  ask: null,
  update: null,
};

// ── Engine status (sidebar and first run) ────────────────────────────────────

listen("setup", ({ payload }) => {
  const { stage, percent, done, total } = payload;
  const last = state.engine;
  const from = last.stage === stage && last.from ? last.from : { done, at: Date.now() };
  const detail = stage.startsWith("Downloading") ? downloaded(done, total, from) : "";
  state.engine = { status: "loading", stage, percent, error: "", detail, from };
  showEngine();
});

/** "1.2 of 5.0 GB · about 6 min left", going by the speed since `from`. */
function downloaded(done, total, from) {
  if (!total) return "";
  const [unit, name, digits] = total >= 1024 ** 3 ? [1024 ** 3, "GB", 1] : [1024 ** 2, "MB", 0];
  const size = `${(done / unit).toFixed(digits)} of ${(total / unit).toFixed(digits)} ${name}`;
  const seconds = (Date.now() - from.at) / 1000;
  if (seconds < 3 || done <= from.done) return size;
  const left = (total - done) / ((done - from.done) / seconds) / 60;
  return `${size} · ${left < 1 ? "under a minute" : left < 90 ? `about ${Math.round(left)} min` : `about ${Math.round(left / 60)} hours`} left`;
}

// The chosen model's server isn't answering (Twyn keeps knocking and connects when it's back).
listen("asleep", ({ payload }) => {
  state.engine = { status: "asleep", stage: "", percent: null, error: payload, attempted:state.engine.attempted };
  finishWake();
  showEngine();
});
listen("ready", ({ payload }) => {
  const resume = document.activeElement === $("#reconnect") ||
    (document.activeElement === document.body && ["asleep","error","loading"].includes(state.engine.status));
  if (state.boot) state.boot.model = payload;
  finishWake();
  state.engine = { status: "ready", stage: "", percent: 100, error: "", model: payload };
  showEngine();
  if (resume && state.page === "chat" && !state.ask && !$(".modal:not([hidden])"))
    $("#message").focus({preventScroll:true});
  // A different model can mean a different body.
  if (!$("#app").hidden) invoke("look_now").then(showLook);
  if (state.page === "models") renderModels();
  if (state.running) act("thinking", "thinking…");
});
listen("slow_warmup", () => {
  toast("This model was slow to start answering. Try a smaller one in Models for faster replies.", 9000);
});
listen("setup_error", ({ payload }) => {
  state.engine = { status: "error", stage: "", percent: null, error: payload.message || payload, review: payload.review, attempted:state.engine.attempted };
  finishWake(payload.review);
  showEngine();
});

let showingProblem = false;
async function showSetupError() {
  if (state.boot && !state.boot.model) return openPage("models");
  if (showingProblem || !["asleep","error"].includes(state.engine.status)) return;
  showingProblem = true;
  try { await setupProblem(state.engine.error); }
  finally { showingProblem = false; }
}
$(".status").onclick = $("#model-details").onclick = showSetupError;

function showEngine() {
  const e = state.engine;
  state.body?.engine(e);
  const status = $(".status");
  status.className = `status ${e.status}`;
  const missing = state.boot && !state.boot.model && !state.boot.fresh;
  const offline = ["error","asleep"].includes(e.status);
  const served = /^(tabbyapi|ollama|lmstudio):/.test(state.boot?.model || "");
  status.disabled = !offline && !missing;
  status.title = offline ? "Connection details" : "";
  const waking = !!state.wake && !missing && e.status !== "ready";
  $("#model-notice").hidden = !offline && !missing && !waking;
  $("#reconnect").hidden = waking;
  $("#reconnect").disabled = waking;
  $("#model-notice span").textContent = waking ? "Waking up…" : missing
    ? "Choose a local model to start chatting."
    : state.wakeError ? state.wakeError
    : e.review && !state.boot?.lockdown ? "Review the saved server to connect."
    : offline && e.attempted && served ? `Open ${{tabbyapi:"TabbyAPI",ollama:"Ollama",lmstudio:"LM Studio"}[state.boot.model.split(":")[0]]} and load your model to reconnect.`
    : offline && e.attempted ? "Couldn’t start. Check Models for help."
    : "Asleep. You can still type.";
  $("#connection-info").textContent = e.error || state.boot?.model_label || "";
  $("#model-details").hidden = !offline || missing;
  $("#model-details").textContent = e.review ? "Review server…" : "Details";
  if (!$("#reconnect").disabled) $("#reconnect").textContent = missing ? "Choose a model" : "Wake";
  $("#local-port").hidden = !served || !offline;
  $("#start-tabby").hidden = !offline || !state.boot?.user_services || !state.boot?.model?.startsWith("tabbyapi:");
  $("#leave-lockdown").hidden = !state.boot?.lockdown;
  $(".status-text").textContent =
    missing ? "Choose a model" :
    e.status === "ready" ? "ready" :
    offline ? "Connection details" :
    e.status === "loading" ? `${e.stage.toLowerCase()}${e.percent != null ? ` ${e.percent}%` : "…"}` : "";
  // The body rests the way the engine really is, and its words say so.
  resting();
  const line = $("#live .waking");
  if (line) fillWaking(line);
  // First run: the progress under the name field.
  const setup = $("#naming .setup");
  if (!setup) return;
  $(".setup-stage", setup).textContent =
    e.status === "ready" ? "Your twyn is awake." : e.status === "loading" ? [e.stage, e.detail].filter(Boolean).join(" · ") : "";
  const bar = $(".bar", setup);
  bar.classList.toggle("indeterminate", e.status === "loading" && e.percent == null);
  $("i", bar).style.width = `${e.status === "ready" ? 100 : e.percent || 0}%`;
  $(".setup-error", setup).hidden = e.status !== "error";
  $(".setup-error span", setup).textContent = e.error;
  updateWake();
}

function clearWake() {
  if (state.wake) clearTimeout(state.wake.timer);
  state.wake = null;
}

// retry_setup starts a worker. Its return tells us nothing about readiness.
function beginWake(review) {
  clearWake();
  state.wakeError = "";
  const attempt = {model:state.boot.model, review};
  state.wake = attempt;
  attempt.timer = setTimeout(() => {
    if (state.wake !== attempt) return;
    clearWake();
    showEngine();
  }, 30000);
  showEngine();
  return attempt;
}

function finishWake(review = false) {
  const attempt = state.wake;
  if (attempt?.checking && state.engine.status !== "ready") return;
  // A user service starts asynchronously. Give the automatic local retry a
  // chance to find the model before offering any saved network alternative.
  if (attempt?.localGrace && (review || state.engine.status === "asleep")) {
    attempt.localGrace = false;
    return;
  }
  if (review && attempt?.review && attempt.model === state.boot?.model &&
      state.page === "chat" && !state.boot.lockdown && !state.ask && !$(".modal:not([hidden])")) {
    attempt.review = false;
    reviewWake(attempt);
    return;
  }
  clearWake();
  state.wakeError = "";
}

function wakeFailed(attempt, error) {
  if (state.wake !== attempt) return;
  clearWake();
  if (state.page === "chat") state.wakeError = String(error);
  else toast(String(error),8000);
  showEngine();
}

async function reviewWake(attempt) {
  attempt.checking = true;
  try {
    const info = await invoke("network_servers");
    if (state.wake !== attempt) return;
    if (awake() || state.boot.lockdown || state.page !== "chat" || state.boot.model !== attempt.model ||
        state.ask || $(".modal:not([hidden])") || !info.saved || !info.urls.includes(info.saved)) {
      clearWake();
      showEngine();
      return;
    }
    clearTimeout(attempt.timer);
    await reviewServer(info.saved,info.warning,attempt);
    if (state.wake === attempt) { clearWake(); showEngine(); }
  } catch (err) { wakeFailed(attempt,err); }
}

async function reconnect(command = "retry_setup", args = {}, review = false) {
  const attempt = beginWake(review);
  attempt.localGrace = command === "start_tabby" && review;
  state.engine.attempted = true;
  try { await invoke(command, args); }
  catch (err) { wakeFailed(attempt,err); }
}

$("#reconnect").onclick = async () => {
  if (!state.boot.model) return openPage("models");
  if (state.wake || awake()) return;
  focusChat();
  const attempt = beginWake(false);
  attempt.checking = true;
  const start = !$("#start-tabby").hidden && await invoke("can_start_tabby").catch(()=>false);
  if (state.wake !== attempt || awake()) return;
  if (state.boot.model !== attempt.model || state.page !== "chat") { clearWake(); showEngine(); return; }
  if (start) {
    clearTimeout(attempt.timer);
    await startTabby(attempt);
    if (state.wake === attempt) { clearWake(); showEngine(); }
  } else if (state.engine.review && !state.boot.lockdown) await reviewWake(attempt);
  else await reconnect("retry_setup", {}, true);
  if (state.page === "chat" && !state.ask && document.activeElement === document.body)
    focusChat();
};
$("#leave-lockdown").onclick = () => changeLockdown(false);
$("#start-tabby").onclick = () => startTabby();
async function startTabby(attempt) {
  if (!await confirmDialog("Wake your local model?", "Twyn can start TabbyAPI on this computer. It may use graphics memory and accept connections according to your TabbyAPI settings.", "Start")) return;
  if (awake() || (attempt && (state.wake !== attempt || attempt.model !== state.boot.model))) return;
  await reconnect("start_tabby", {}, !!attempt);
}
$("#local-port").onclick = async () => {
  const id = state.boot.model;
  const port = h("input", {class:"confirm-input", type:"number", min:"1024", max:"65535",
    "aria-label":"Local server port", value:id.startsWith("tabbyapi:") ? "5001" : id.startsWith("ollama:") ? "11434" : "1234"});
  if (await confirmDialog("Connect on this computer", `Check 127.0.0.1 for ${id}. If the loaded model matches, Twyn will use this server for chat and tool results and remember its port.`, "Connect", port, () => !!port.value && port.validity.valid))
    await reconnect("connect_local_port", {id, port:Number(port.value)});
};

// ── First run ─────────────────────────────────────────────────────────────────

const intro = { data: null, pick: 0, stops: [], skip: null, named: false };

function stage(id) {
  document.querySelectorAll(".stage").forEach((s) => s.classList.toggle("on", s.id === id));
}

/** Wait, unless the user clicks or presses Enter to move on. */
function beat(ms) {
  return new Promise((resolve) => {
    const t = setTimeout(done, ms);
    function done() { clearTimeout(t); intro.skip = null; resolve(); }
    intro.skip = done;
  });
}
// The same Enter must not also act on the stage it reveals.
document.addEventListener("keydown", (e) => {
  if (e.key === "Enter" && intro.skip) { e.preventDefault(); e.stopImmediatePropagation(); intro.skip(); }
});
$("#intro").addEventListener("click", (e) => { if (intro.skip && !e.target.closest("button,input,.card-choice")) intro.skip(); });

async function runIntro() {
  $("#intro").hidden = false;
  intro.data = await invoke("intro");
  const d = intro.data;

  // Closed during setup: carry on with the twyn that was chosen.
  const { model, model_label, name } = state.boot;
  if (model) {
    await choose({ id: model, label: model_label }, name);
    if (!$("#naming").classList.contains("on")) showChoices();
    return;
  }

  // 1. The scan: a wireframe being scanned while the computer is read out.
  stage("scan");
  const stopScan = spin($("#scan canvas"), "icosahedron", "#cfd6dd", null, 1.6);
  const list = $("#scan ul");
  for (const item of d.scan) {
    await sleep(750);
    const v = h("span", { class: "v" });
    list.append(h("li", {}, h("span", { class: "k" }, item.label), h("span", {}, v)));
    typeOut(v, item.value);
    // A card worth more than most computers gets a small reaction.
    if (item.flex) setTimeout(() => v.parentElement.append(h("span", { class: "dayum" }, "dayum")), 500);
  }
  await sleep(300);
  $(".scan-head").classList.add("done");
  $(".scan-head span:last-child").textContent = "scan complete";
  await beat(1800);
  stopScan();

  // 2. Welcome to twyn.
  stage("welcome");
  $("#welcome").classList.add("play");
  await beat(5400);

  // 3. The computer in plain words.
  stage("machine");
  const plain = $("#machine .plain");
  d.plain.forEach((line) => plain.append(h("li", {}, line)));
  await sleep(500);
  for (const li of plain.children) { li.classList.add("on"); await sleep(1100); }
  $("#machine .tier").textContent = d.tier || "";
  $("#machine .found").textContent = d.choices.length ? "Here are your model options." : "Twyn couldn’t find a model likely to answer quickly.";
  $("#machine .verdict").classList.add("on");
  await new Promise((resolve) => { $("#to-choose").onclick = resolve; intro.skip = resolve; });
  intro.skip = null;
  showChoices();
}

function typeOut(el, text) {
  let n = 0;
  const step = Math.max(1, Math.ceil(text.length / 12));
  const t = setInterval(() => {
    n += step;
    el.textContent = text.slice(0, n);
    if (n >= text.length) clearInterval(t);
  }, 30);
}

// 4. Choose your twyn: three spinning solids, each with its skills on this computer.
function showChoices() {
  const d = intro.data;
  stage("choose");
  intro.stops.forEach((s) => s());
  intro.stops = [];
  const cards = $("#choose .cards");
  cards.replaceChildren();
  $("#pick").hidden = !d.choices.length;
  if (!d.choices.length) {
    cards.append(h("p",{class:"dim"},"No model met the speed and memory checks. Close other apps and reopen Twyn, or choose a model manually. Replies may be slow."));
    $("#manual").textContent = "Browse all models";
    return;
  }
  intro.pick = Math.max(0, d.choices.findIndex((c) => c.id === d.recommended));
  d.choices.forEach((c, i) => {
    const canvas = h("canvas");
    const card = h("div", { class: "card-choice", tabindex: 0, style: `--c:${c.color || "#cfd6dd"}`, onkeydown: (e) => e.key === "Enter" && select(i), onclick: () => select(i), ondblclick: () => choose(c) },
      canvas,
      c.id === d.recommended ? h("span", { class: "badge" }, "recommended for this computer") : null,
      h("p", { class: "title" }, c.title || c.label),
      h("p", { class: "label" }, c.label),
      h("p", { class: "blurb" }, c.blurb),
      c.skills.length
        ? h("div", { class: "skills" }, c.skills.map((s) => h("div", { class: "skill" },
            h("span", {}, s.name),
            h("div", { class: "bar" }, h("i", { style: `width:${Math.round(s.value * 100)}%` })),
            h("span", { class: "what" }, s.what),
          )))
        : h("div", { class: "facts" }, c.served.map(([k, v]) => h("div", {}, h("b", {}, k), v))),
      h("p", { class: "sources" }, c.sources),
    );
    cards.append(card);
    const body = glass(canvas, { shape: c.shape || "icosahedron", color: c.color || "#9fe0ff", speed: 0.55, zoom: 0.85 });
    intro.stops.push(body.stop);
  });
  select(intro.pick);
}

function select(i) {
  intro.pick = i;
  document.querySelectorAll(".card-choice").forEach((c, j) => c.classList.toggle("on", i === j));
  const c = intro.data.choices[i];
  $("#pick").textContent = `Choose ${c.title || c.label}`;
}

document.addEventListener("keydown", (e) => {
  if (!$("#choose").classList.contains("on") || document.querySelector(".modal:not([hidden]), dialog[open]")) return;
  const n = intro.data.choices.length;
  if (!n) return;
  if (e.key === "ArrowRight") select((intro.pick + 1) % n);
  if (e.key === "ArrowLeft") select((intro.pick + n - 1) % n);
  if (e.key === "Enter" && !e.target.closest("button")) choose();
});
$("#pick").onclick = () => choose();

async function choose(model, name = "") {
  const c = await checkCapacity(model || intro.data.choices[intro.pick]);
  if (!c) return;
  intro.stops.forEach((s) => s());
  intro.stops = [];
  state.engine = { status: "loading", stage: "Starting", percent: null, error: "" };
  stage("naming");
  $("#naming-title").textContent = c.title ? `${c.title} · ${c.label}` : c.label;
  $("#name-input").value = name;
  intro.named = !!name;
  showEngine();
  setTimeout(() => $("#name-input").focus(), 400);
  try { await invoke("use_model", { id: c.id }); }
  catch (e) { state.engine = { status: "error", error: String(e) }; showEngine(); }
  const { shape, color } = await invoke("look_now");
  intro.stops.push(glass($("#naming .chosen-shape"), { shape, color, speed: 0.45, zoom: 0.9 }).stop);
}

// 5. Name it while it downloads; wake it once both are done.
function updateWake() {
  if (intro.named && state.engine.status === "ready") return wake();
  $("#wake").disabled = intro.named || !$("#name-input").value.trim();
  $("#wake").textContent = intro.named ? "Waking up when it's ready…" : "Wake up";
}
$("#name-input").addEventListener("input", () => { intro.named = false; updateWake(); });
$("#name-form").onsubmit = (e) => { e.preventDefault(); if (!$("#wake").disabled) named(); };
$("#wake").onclick = named;

function named() {
  intro.named = true;
  invoke("rename", { name: $("#name-input").value }).catch((e) => toast(String(e)));
  updateWake();
}

$("#retry").onclick = async () => {
  try {
    const current = await invoke("look_now");
    const choice = await checkCapacity({ id: current.model });
    if (choice) await invoke("use_model", { id: choice.id });
  } catch (e) { toast(String(e),7000); }
};
$("#back-to-choose").onclick = async () => { await invoke("cancel_setup"); showChoices(); };
$("#manual").onclick = () => pickManually();

async function wake() {
  intro.named = false;
  try {
    await invoke("finish_intro", { name: $("#name-input").value });
  } catch (e) { updateWake(); return toast(String(e)); }
  intro.stops.forEach((s) => s());
  $("#intro").hidden = true;
  await enterApp(true);
}

/** Every model, for people who know what they want. */
async function pickManually() {
  const rows = await invoke("model_list");
  const refresh = () => { close(); return pickManually(); };
  const network = await networkButton(refresh);
  const close = () => modal.remove();
  const modal = h("div", { class: "modal", onclick: (e) => e.target === modal && close() },
    h("div", { class: "card glass model-picker" },
      h("h2", {}, "All models"),
      h("p", { class: "dim" }, "Twyn's suggestions are tuned to this computer. A model that doesn't fit will be slow or won't start."),
      network,
      h("div", {class:"model-options"}, rows.map((r) => modelRow(r, async () => { close(); await choose({ id: r.id, label: r.label }); }, refresh))),
      h("div", { class: "row" }, h("button", { onclick: close }, "Back")),
    ));
  document.body.append(modal);
}

// ── The app ───────────────────────────────────────────────────────────────────

async function enterApp(greet) {
  $("#app").hidden = false;
  if (greet) state.boot = await invoke("boot");
  applyPolicy(state.boot);
  const chats = await refreshChats();
  if (greet || !chats.length) await newChat();
  else await openChat(chats[0].id);
}

function applyPolicy(boot) {
  const locked = boot.lockdown;
  $("#lockdown-status").hidden = $("#lockdown-mark").hidden = !locked;
  $("#message").spellcheck = $("#me-text").spellcheck = !locked;
  showLook(boot);
  showEngine();
}

$("#lockdown-status").onclick = () => openPage("settings","Access");

async function changeLockdown(on) {
  const message = on
    ? "Local models and your Worldpapers HUD stay available. Cloud models, network servers, web search, downloads, updates, file and terminal tools, and routines pause. Only use local model apps you trust to stay offline."
    : "Twyn can access the network again. Saved tools, routines, and update preferences will resume.";
  if (!await confirmDialog(`Turn ${on ? "on" : "off"} Lockdown?`,
      `${message} This applies to both apps and stops current work.`, on ? "Go offline" : "Turn off")) return;
  try { await invoke("set_lockdown", { on }); }
  catch (e) { toast(`Couldn’t save Lockdown: ${e}`, 8000); }
}

listen("lockdown_changed", async ({ payload }) => {
  clearWake();
  state.wakeError = "";
  if (payload) { clearHudStream(); window.mirrorUntil=0; }
  if (!state.boot || $("#app").hidden) return location.reload();
  state.boot.lockdown = payload;
  if (state.ask) closeAsk();
  if (state.running) {
    const pending = state.pending;
    dropLive();
    finishRun();
    restoreMessage(pending);
  }
  state.engine = { status: "idle", stage: "", percent: null, error: "" };
  state.update = null;
  $("#toast").hidden = true;
  showEngine();
  state.boot = await invoke("boot");
  if (state.boot.fresh) return location.reload();
  applyPolicy(state.boot);
  if (state.page === "settings" || state.page === "models") await openPage(state.page);
  if (drawer.dataset.tab === "abilities") await renderAbilities();
  toast(payload ? "Lockdown is on · offline" : "Lockdown is off");
});

/** Compact age for the Recent column. */
function ago(seconds) {
  if (!seconds) return "";
  const s = Math.max(0, Date.now() / 1000 - seconds);
  if (s < 60) return "now";
  if (s < 3600) return `${Math.floor(s / 60)}m`;
  if (s < 86400) return `${Math.floor(s / 3600)}h`;
  return `${Math.floor(s / 86400)}d`;
}

const historyQuery = h("input", {type:"search", maxlength:128, autocomplete:"off", spellcheck:"false",
  placeholder:"Search messages", "aria-label":"Search saved messages on this device"});
const historyScope = h("select", {"aria-label":"Search scope"},
  h("option", {value:"all"}, "All chats"), h("option", {value:"current"}, "This chat"));
const historyResults = h("nav", {class:"chat-list history-results", hidden:true, "aria-label":"Message matches"});
$(".recent").after(h("div", {class:"history-search"}, historyQuery, historyScope));
$(".chat-list").after(historyResults);
let historyVersion = 0, historyTimer, recentVersion = 0;

function searchRecent() {
  clearTimeout(historyTimer);
  const version = ++historyVersion;
  const query = historyQuery.value.trim();
  const scope = historyScope.value === "current" ? state.chat?.id : null;
  $(".chat-list").hidden = !!query;
  historyResults.hidden = !query;
  historyResults.replaceChildren();
  if (!query) return;
  const status = h("span", {class:"note", role:"status"}, "Searching…");
  historyResults.append(status);
  if (scope === undefined) {
    status.textContent = "Open a chat to search it.";
    return;
  }
  historyTimer = setTimeout(async () => {
    try {
      const hits = await invoke("search_chats", {query, scope});
      if (version !== historyVersion) return;
      status.textContent = hits.length === 40 ? "First 40 matches" :
        hits.length ? `${hits.length} ${hits.length === 1 ? "match" : "matches"}` : "No messages found.";
      for (const hit of hits) {
        historyResults.append(h("button", {class:"history-hit", onclick:() => {
          if (version === historyVersion) openChat(hit.id, {hit, query, version});
        }}, h("span", {}, hit.title), h("small", {}, `${hit.reply ? "Twyn" : "You"} · ${hit.snippet}`)));
      }
    } catch {
      if (version === historyVersion) status.textContent = "Couldn’t search messages.";
    }
  }, 200);
}
historyQuery.oninput = historyScope.onchange = searchRecent;
historyQuery.onkeydown = e => {
  if (e.key === "Escape") {
    e.preventDefault();
    historyQuery.value = "";
    searchRecent();
  }
  if (e.key === "Enter" && !e.isComposing) $("button", historyResults)?.click();
};
window.addEventListener("focus", () => { if (historyQuery.value) searchRecent(); });

function pinMenu(e, c) {
  e.preventDefault();
  $(".pin-menu")?.remove();
  const anchor = $(".title", e.currentTarget);
  const button = h("button", {class:"pin-menu", onclick:async () => {
    button.onblur = null;
    button.remove();
    try {
      await invoke("pin_chat", {id:c.id, pinned:!c.pinned});
      await refreshChats();
      $(".chat-list").scrollTop = 0;
    } catch (err) { toast(String(err)); }
  }}, c.pinned ? "Unpin chat" : "Pin chat");
  button.onmousedown = event => event.preventDefault();
  button.onblur = () => button.remove();
  button.onkeydown = event => {
    if (event.key === "Escape") anchor.focus();
  };
  document.body.append(button);
  const rect = anchor.getBoundingClientRect();
  button.style.left = `${Math.min(e.clientX || rect.left, innerWidth-button.offsetWidth-8)}px`;
  button.style.top = `${Math.min(e.clientY || rect.bottom, innerHeight-button.offsetHeight-8)}px`;
  button.focus({preventScroll:true});
}

function pinIcon() {
  const pin = h("span", {class:"chat-pin",title:"Pinned",role:"img","aria-label":"Pinned"});
  pin.innerHTML = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="m14 3 7 7-2 1-4 4v4L5 9h4l4-4zM10 14l-7 7"/></svg>';
  return pin;
}

async function refreshChats() {
  const version = ++recentVersion;
  searchRecent();
  const chats = await invoke("chats");
  if (version !== recentVersion) return chats;
  const nav = $(".chat-list");
  // Redraw only when the list itself changed (a new chat, a title, the order, the open one).
  const key = JSON.stringify([state.chat?.id, chats.map((c) => [c.id, c.title, ago(c.updated), c.pinned])]);
  if (nav.dataset.key === key) return chats;
  nav.dataset.key = key;
  // Leave the returned list chronological so startup resumes the latest conversation.
  const ordered = [...chats].sort((a,b) => Number(!!b.pinned)-Number(!!a.pinned));
  nav.replaceChildren(...ordered.map((c) => h("div", {
      class: `chat-item${state.chat && c.id === state.chat.id ? " on" : ""}`,
      onclick: () => openChat(c.id),
      oncontextmenu: e => pinMenu(e,c),
    },
    ...(c.pinned ? [pinIcon()] : []),
    h("button", { class: "title" }, c.title),
    h("span", { class: "when" }, ago(c.updated)),
    h("button", { class: "del", title: "Delete chat", "aria-label": "Delete chat", onclick: (e) => { e.stopPropagation(); deleteChat(c.id, c.title); } }, "×"),
  )));
  return chats;
}

function show(page) {
  if (page !== "chat") clearMemoryNote();
  state.page = page;
  document.querySelectorAll("main .page").forEach((p) => (p.hidden = p.id !== `page-${page}`));
  document.querySelectorAll(".nav").forEach((b) => b.classList.toggle("on", b.dataset.page === page));
}

let draftTimer, draftWrite = Promise.resolve(), switching = false;
function saveDraft() {
  clearTimeout(draftTimer);
  draftTimer = null;
  const id = state.chat?.id, draft = $("#message").value;
  if (!id) return Promise.resolve(true);
  draftWrite = draftWrite.then(() => invoke("save_draft", {id, draft})).then(() => true, e => {
    toast(`Couldn't save this draft: ${e}`);
    return false;
  });
  return draftWrite;
}

function restoreMessage(text) {
  if (!text) return;
  const box = $("#message");
  if (box.value) {
    // A follow-up already belongs to the composer. Keep the failed request separate.
    const copy = h("button", {onclick:async () => {
      try { await navigator.clipboard.writeText(text); toast("Copied"); }
      catch { toast("Select the message to copy it."); }
    }}, "Copy");
    $(".messages").append(h("div", {class:"note-line"}, "Unsent · your draft is unchanged", userMsg(text), copy));
    return;
  }
  box.value = text;
  grow();
  saveDraft();
}

async function switchChat(id, match) {
  if (switching) return false;
  switching = true;
  const box = $("#message");
  const previous = state.chat, draft = box.value;
  try {
    if (!(await saveDraft())) return false;
    if (previous && box.value !== draft) return false;
    const next = await (id ? invoke("open_chat", {id}) : invoke("new_chat"));
    // Edits made during a slow load belong to the visible chat.
    if (state.chat !== previous || (previous && box.value !== draft)) {
      toast("Kept this chat open because the draft changed.");
      return false;
    }
    if (match) {
      const {hit, query, version} = match;
      if (version !== historyVersion) return false;
      const turn = next.turns[hit.turn];
      const text = turn && (hit.reply ? splitHistory(turn[1]).text : turn[0]);
      if (!text?.toLowerCase().includes(query.toLowerCase())) {
        searchRecent();
        toast("That message is no longer available.");
        return false;
      }
    }
    // On startup, keep anything typed before the first chat was loaded.
    if (!previous && box.value && next.draft && box.value !== next.draft) {
      state.chat = id ? await invoke("new_chat") : next;
      saveDraft();
    } else {
      state.chat = next;
      if (previous || !box.value) box.value = next.draft || "";
      else saveDraft();
    }
    show("chat");
    grow();
    return true;
  } catch (e) {
    if (match) searchRecent();
    toast(String(e));
    return false;
  } finally {
    switching = false;
  }
}

async function openChat(id, match) {
  if (state.running && (match || (state.chat && state.chat.id !== id))) return toast("Your twyn is still answering. Stop it first.");
  if (!(await switchChat(id, match))) return;
  renderChat(match?.hit);
  refreshChats();
  if (!match) $("#message").focus();
}

async function newChat() {
  if (state.running) return toast("Your twyn is still answering. Stop it first.");
  if (!(await switchChat())) return;
  if (!awake() || !state.boot.model) {
    renderChat();
    refreshChats();
    $("#message").focus();
    return;
  }
  startLive();
  renderChat();
  refreshChats();
  $("#message").focus();
  try { await invoke("greet", { chat: state.chat.id, turn: state.turn }); }
  catch (e) { dropLive(); finishRun(); toast(String(e)); }
}

async function deleteChat(id, title) {
  if (!(await confirmDialog(`Delete “${title}”?`, "The chat is erased from this computer.", "Delete"))) return;
  if (state.running && state.chat?.id === id) await stop();
  if (state.chat?.id === id) {
    clearTimeout(draftTimer);
    await draftWrite;
  }
  try { await invoke("delete_chat", { id }); }
  catch (e) { return toast(String(e)); }
  const active = state.chat?.id === id;
  if (active) {
    state.chat = null;
    $("#message").value = "";
  }
  const chats = await refreshChats();
  if (active && !state.chat) {
    if (chats.length) openChat(chats[0].id);
    else newChat();
  }
}

/** Keep the chat identity and glass body in sync. */
function showLook(look) {
  if (typeof look.auto_mode === "boolean") $("#auto-mark").hidden = !look.auto_mode;
  if (look.permission_mode) $("#auto-mark").textContent = look.permission_mode;
  showName(look.name);
  const key = `${look.shape} ${look.color}`;
  if (state.bodyKey === key) return;
  state.body?.stop();
  // A fresh canvas: a WebGL canvas can't be reused once its context is released.
  const old = $(".chat-dock .twyn-glass"), canvas = h("canvas", { class: "twyn-glass", "aria-hidden": "true" });
  old.replaceWith(canvas);
  state.body = null;
  try {
    state.body = glass(canvas, { shape: look.shape, color: look.color, speed: .34, zoom: 0.75,
      software: state.boot?.software_rendering });
    state.body.engine(state.engine);
  } catch (e) {
    invoke("ui_log", {message:`Chat graphics unavailable: ${e}`}).catch(() => {});
    return;
  }
  state.bodyKey = key;
  // A new body picks up what the old one was doing.
  const doing = state.doing;
  state.doing = null;
  if (doing) act(...doing.split("\n"));
}

function showName(name) {
  if (state.boot) state.boot.name = name;
  $(".twyn-name").textContent = name || "Twyn";
  $(".twyn-name-side").textContent = name || "";
  $("#message").placeholder = `Message ${name || "Twyn"}`;
}

/** Whether the model can answer right now. */
const awake = () => state.engine.status === "ready";

/**
 * What the body shows while it isn't busy with a tool: asleep (light out) or waking (light
 * rising with the engine's real progress) until its model can answer; then thinking or idle.
 */
function resting() {
  const e = state.engine;
  if (e.status === "asleep" || e.status === "error" || e.status === "idle") act("asleep", "");
  else if (e.status === "loading") {
    act("waking", "");
  } else if (awake() && state.running && !state.live?.text) act("thinking", "thinking…");
  else if (awake() && !state.running) act("idle", "");
}

/** The chat's line while a message waits for the model: what's really happening, with progress. */
function fillWaking(el) {
  const e = state.engine;
  const text =
    e.status === "loading" ? `${e.stage}${e.percent != null ? ` · ${e.percent}%` : "…"}` :
    e.status === "asleep" ? `${e.error}. Twyn keeps trying and will answer as soon as it's back.` :
    e.status === "error" ? e.error : "Getting ready…";
  if ($("span", el)?.textContent !== text) {
    const parts = [h("span", {}, text)];
    if (e.status === "loading") parts.push(h("div", { class: `bar${e.percent == null ? " indeterminate" : ""}` }, h("i", { style: `width:${e.percent ?? 0}%` })));
    el.replaceChildren(...parts);
  } else {
    const bar = $(".bar i", el);
    if (bar) bar.style.width = `${e.percent ?? 0}%`;
  }
}

function startLive() {
  state.turn++;
  clearMemoryNote();
  clearTimeout(abilityPreview);
  state.running = true;
  state.body?.busy(true);
  state.live = { text: "", lines: [], host: "", waiting: false, firstText: 0 };
  if (awake()) act("thinking", "thinking…");
  else resting();
  setComposer();
}

/** What the twyn's body shows it doing, with a few words above its head. Sent on change only. */
function act(kind, words) {
  // It can only be thinking when its model is awake; otherwise it's asleep or waking up.
  if (kind === "thinking" && !awake()) return resting();
  const key = `${kind}\n${words}`;
  if (state.doing === key) return;
  state.doing = key;
  state.body?.activity?.(kind, words);
}

/** A tool starting: the body's activity and words for it (see RunEvent::Tool). */
function toolActivity({ tool, target }) {
  switch (tool) {
    case "web": return ["web", "searching the web"];
    case "page": return ["web", target ? `reading ${target}` : "reading a page"];
    case "read": return ["read", target ? `reading ${target}` : "reading a file"];
    case "write": return ["write", target ? `writing ${target}` : "writing a file"];
    case "command": return ["command", "running a command"];
    case "memory": return ["memory", "saving a memory"];
    case "routine": return ["memory", "saving a routine"];
    default: return ["thinking", "working…"];
  }
}

/** Draw a whole chat: only when one is opened. New messages are added one at a time. */
function renderChat(hit) {
  clearMemoryNote();
  const box = $(".messages");
  const parts = [];
  let target;
  for (const [index, [said, reply]] of state.chat.turns.entries()) {
    if (said) parts.push(userMsg(said));
    parts.push(twynMsg(reply));
    if (hit?.turn === index) target = parts.at(hit.reply ? -1 : -2);
  }
  if (state.pending) parts.push(userMsg(state.pending, true));
  if (state.live) parts.push(liveMsg());
  if (hudStream?.chat === state.chat.id && !state.running)
    parts.push(...previewHud());
  box.replaceChildren(...parts);
  if (target) {
    target.classList.add("history-match");
    target.tabIndex = -1;
    target.focus({preventScroll:true});
    target.scrollIntoView({block:target.offsetHeight > box.clientHeight ? "start" : "center"});
  } else box.scrollTop = box.scrollHeight;
}

function userMsg(text, pending = false) {
  return h("div", { class: "msg user", id: pending ? "pending" : null }, text);
}
function twynMsg(text) {
  const saved = splitHistory(text);
  const row = activityRow();
  showActivity(row, saved.lines, false);
  const words = h("div", { class: "reply" });
  words.innerHTML = renderReply(saved.text);
  const body = h("div", { class: "body" }, row, words);
  return h("div", { class: "msg twyn" }, body);
}

/** The reply being written: its search trail, its words so far, and a typing hint. */
function liveMsg() {
  const el = h("div", { class: "msg twyn live", id: "live" },
    h("div", { class: "body" },
      activityRow(),
      h("div", { class: "reply" }),
      h("div", { class: "typing" }, h("span"), h("span"), h("span")),
      h("div", { class: "dim waking", hidden: true })));
  fillLive(el);
  return el;
}

/** Bring the live reply up to date, touching only what changed. */
function fillLive(el) {
  const live = state.live;
  const row = $(".activity", el);
  if (row.dataset.step !== String(live.lines.length) || row.dataset.host !== live.host) {
    showActivity(row, live.lines, true, live.host);
    row.dataset.host = live.host;
  }
  const reply = $(".reply", el);
  if (reply.dataset.text !== live.text) {
    reply.dataset.text = live.text;
    reply.innerHTML = renderReply(live.text);
  }
  const quiet = !live.text.trim() && !row.classList.contains("working");
  $(".typing", el).hidden = !quiet;
  const waking = $(".waking", el);
  waking.hidden = !(quiet && live.waiting);
  if (!waking.hidden) fillWaking(waking);
}

/** Keep the view pinned to the bottom while it's being read there. */
function updateLive() {
  const box = $(".messages");
  const pinned = box.scrollHeight - box.scrollTop - box.clientHeight < 80;
  let el = $("#live");
  if (!el) box.append((el = liveMsg()));
  else fillLive(el);
  if (pinned) box.scrollTop = box.scrollHeight;
}

/** The reply is saved: the same element becomes the finished message, nothing redrawn. */
function settleLive(reply) {
  $("#pending")?.removeAttribute("id");
  const el = $("#live");
  if (!el) return;
  el.removeAttribute("id");
  el.classList.remove("live");
  el.querySelectorAll(".typing, .waking").forEach((n) => n.remove());
  const saved = splitHistory(reply);
  const row = $(".activity", el);
  showActivity(row, saved.lines, false);
  $(".elapsed", row).textContent = "";
  const body = $(".reply", el);
  if (body.dataset.text !== saved.text) body.innerHTML = renderReply(saved.text);
  delete body.dataset.text;
}

/** Nothing was saved: take the unsent message and the unfinished reply back off the page. */
function dropLive() {
  $("#pending")?.remove();
  $("#live")?.remove();
}

let memoryFade, memoryClear;
function clearMemoryNote() {
  clearTimeout(memoryFade);
  clearTimeout(memoryClear);
  const note = $("#memory-note");
  note.classList.remove("visible");
  note.textContent = "";
}

function showMemoryNote() {
  if (state.page !== "chat") return;
  clearTimeout(memoryFade);
  clearTimeout(memoryClear);
  const note = $("#memory-note");
  note.textContent = `${$(".twyn-name").textContent || "Twyn"} saved a memory to Me`;
  note.classList.add("visible");
  memoryFade = setTimeout(() => note.classList.remove("visible"), 4000);
  memoryClear = setTimeout(clearMemoryNote, 6500);
}

listen("memory_saved", ({payload}) => {
  if (state.chat?.id !== payload.chat || state.page !== "chat") return;
  state.body?.strike();
  showMemoryNote();
});

let hudStream = null;
function previewHud() {
  const nodes = [userMsg(hudStream.question), twynMsg(hudStream.text || "Thinking…")];
  for (const node of nodes) node.classList.add("hud-preview");
  return nodes;
}
function clearHudStream() {
  hudStream = null;
  document.querySelectorAll(".hud-preview").forEach(node=>node.remove());
}
listen("hud_stream", ({payload:e})=>{
  if (e.kind==="start") {
    clearHudStream();
    hudStream={chat:e.chat,turn:e.turn,question:e.text,text:""};
  } else if (hudStream?.turn!==e.turn) return;
  else if (e.kind==="end") return clearHudStream();
  else if (e.kind==="clear") hudStream.text="";
  else hudStream.text+=e.text;
  if (state.running || state.chat?.id!==e.chat) return;
  const box=$(".messages"), follow=box.scrollHeight-box.scrollTop-box.clientHeight<60;
  const reply=box.querySelector(".hud-preview .reply");
  if (reply) reply.innerHTML=renderReply(hudStream.text || "Thinking…");
  else box.append(...previewHud());
  if (follow) box.scrollTop=box.scrollHeight;
});
listen("mirror_ready", ()=>{ window.mirrorUntil=performance.now()+3500; });
listen("mirror_touch", ()=>state.body?.strike());
listen("mirror_spin", ({payload})=>state.body?.syncSpin?.(payload));
listen("hud_activity", ({payload:kind}) => {
  if (state.running) return;
  state.body?.busy(kind !== "idle");
  if (kind === "idle") resting();
  else if (kind === "speaking") { state.body?.speak(); act("idle",""); }
  else if (kind === "waiting") act("waiting","waiting for you");
  else if (kind === "thinking" || kind === "waking") restingHud();
  else act(...toolActivity({tool:kind}));
  function restingHud() { if (awake()) act("thinking","thinking…"); else resting(); }
});

listen("hud_chat_saved", async ({payload:{id,memory}}) => {
  if (hudStream?.chat===id) clearHudStream();
  await refreshChats();
  if (state.chat?.id !== id) {
    $(".chat-list").scrollTop = 0;
    toast("HUD chat saved in Recent");
    return;
  }
  if (state.chat?.id !== id || state.running) return;
  const saved = await invoke("open_chat", {id}).catch(()=>null);
  if (!saved || state.chat?.id !== id || state.running) return;
  state.chat = saved;
  renderChat();
  if (memory) showMemoryNote();
});

listen("world_approval", ({payload}) => {
  if (payload.kind === "ask") askApproval(payload);
  else if (payload.kind === "routine") askRoutine(payload);
  else if (payload.kind === "closed" && state.ask?.world) closeAsk();
  if (state.ask && payload.kind !== "closed") {
    state.ask.world = true;
    $("#ask .small").append(" · Worldpapers");
  }
});

listen("run", ({ payload }) => {
  const { chat, event } = payload;
  if (!state.running || payload.turn !== state.turn) return;
  if (!state.chat || chat !== state.chat.id) {
    if (["done", "failed", "no_greeting"].includes(event.kind)) finishRun();
    return;
  }
  switch (event.kind) {
    case "no_greeting":
      dropLive();
      finishRun();
      break;
    case "waiting": state.live.waiting = true; resting(); updateLive(); break;
    case "reply":
      if (!state.live.firstText && event.text.trim()) state.live.firstText = performance.now();
      if (event.text.trim()) { state.body?.speak(); act("idle", ""); }
      state.live.waiting = false; state.live.text += event.text; updateLive(); break;
    case "clear": state.live.text = ""; state.live.firstText = 0; act("thinking", "thinking…"); updateLive(); break;
    case "step":
      state.live.lines.push(event.line);
      state.live.host = "";
      state.live.waiting = false;
      updateLive(); timeActivity();
      break;
    case "tool":
      if (event.phase === "start") {
        state.live.toolStarted = true;
        act(...toolActivity(event));
      }
      else act("thinking", "thinking…");
      break;
    // The record names the site being read while a page loads.
    case "visit": state.live.host = hostOf(event.url); updateLive(); break;
    case "ask": act("waiting", "waiting for you"); askApproval(event); break;
    case "routine": act("waiting", "waiting for you"); askRoutine(event); break;
    case "done": {
      state.chat = event.chat;
      const turns = event.chat.turns;
      settleLive(turns.length ? turns[turns.length - 1][1] : "");
      finishRun();
      break;
    }
    case "failed": {
      const said = state.pending;
      const possibleEffect = state.live?.toolStarted || state.live?.lines.some(s => s.startsWith("› "));
      dropLive();
      finishRun();
      if (!possibleEffect) restoreMessage(said);
      $(".messages").append(h("p", { class: "note-line" }, event.message + (possibleEffect ? " Check Settings → Access → Tool activity before trying again." : "")));
      break;
    }
  }
});

function finishRun() {
  clearTimeout(elapsedTimer);
  state.running = false;
  state.body?.busy(false);
  act("idle", "");
  state.live = null;
  state.pending = "";
  closeAsk();
  setComposer();
  refreshChats();
}

async function send() {
  const box = $("#message");
  const text = box.value.trim();
  if (!text || !state.chat || switching) return;
  if (["/abilities", "/skills", "/debug"].includes(text.toLowerCase())) {
    box.value = ""; grow(); saveDraft();
    return openDrawer(text.toLowerCase()==="/skills"?"abilities":text.toLowerCase().slice(1));
  }
  if (state.running) return;
  if (/^\/lockdown(?:\s|$)/i.test(text)) {
    const arg = text.slice(9).trim().toLowerCase();
    if (!["", "on", "off", "status"].includes(arg)) return toast("Usage: /lockdown [on|off|status]");
    box.value = ""; grow(); saveDraft();
    const locked = state.boot.lockdown;
    if (arg === "status" || arg === (locked ? "on" : "off")) return toast(`Lockdown is ${locked ? "on" : "off"}`);
    return changeLockdown(!locked);
  }
  if (text.toLowerCase()==="/desktop") {
    box.value = ""; grow(); saveDraft();
    return startCompanion();
  }
  if (!state.boot.model || ["error","asleep"].includes(state.engine.status)) {
    saveDraft();
    if (!state.wake) $("#model-notice span").textContent = state.boot.model ? "Draft kept. Wake to send." : "Draft kept. Choose a model first.";
    return;
  }
  box.value = "";
  grow();
  saveDraft();
  state.pending = text;
  startLive();
  const list = $(".messages");
  list.append(userMsg(text, true), liveMsg());
  list.scrollTop = list.scrollHeight;
  try { await invoke("send", { chat: state.chat.id, message: text, turn: state.turn }); }
  catch (e) { dropLive(); finishRun(); restoreMessage(text); toast(String(e)); }
}

async function stop() {
  if (!state.running || state.stopping) return;
  const turn = state.turn, chat = state.chat.id;
  state.stopping = true;
  setComposer();
  try { if(!await invoke("stop",{chat,turn})) return; }
  catch(e) { return toast(String(e)); }
  finally { state.stopping = false; setComposer(); }
  if (!state.running || state.turn !== turn || state.chat?.id !== chat) return;
  const started = state.live?.lines.some(line => line.startsWith("› ")) || state.live?.toolStarted;
  const pending = state.pending;
  dropLive();
  finishRun();
  if (!started && !$("#message").value) restoreMessage(pending);
  $("#message").focus();
  toast(started ? "Reply stopped. Check Settings → Access → Tool activity before retrying." : "Reply stopped", started ? 7000 : 2500);
}

function setComposer() {
  const btn = $("#send-btn");
  btn.disabled = !!state.stopping;
  btn.classList.toggle("stop", state.running);
  btn.textContent = state.stopping ? "…" : state.running ? "■" : "↑";
  btn.setAttribute("aria-label", state.stopping ? "Stopping" : state.running ? "Stop" : "Send");
}

function grow() {
  const box = $("#message");
  box.style.height = "auto";
  box.style.height = `${Math.min(box.scrollHeight, 200)}px`;
}

$("#composer").onsubmit = (e) => { e.preventDefault(); state.running ? stop() : send(); };
function focusChat() {
  const box = $("#message");
  box.focus({preventScroll:true});
  invoke("focus_composer").then(() => {
    // A click that reactivates a window can blur the field after pointerdown.
    // Never override another input, approval, text selection or active editor.
    if (document.activeElement === document.body && state.page === "chat" &&
        !state.ask && !$(".modal:not([hidden])") && !window.getSelection()?.toString())
      box.focus({preventScroll:true});
  }).catch(() => {
    if (!document.hasFocus()) toast("Couldn't focus the chat window.");
  });
}
// Keyboard ownership is independent of the animation lease. A paused mirror
// can still have a HUD editor open when a desktop field is clicked.
document.addEventListener("pointerdown", e => {
  if (e.isTrusted && e.button === 0 && e.isPrimary &&
      e.target.closest("input,textarea,#composer") && !e.target.closest("button"))
    invoke("release_hud_focus").catch(()=>{});
}, true);
$("#composer").addEventListener("pointerdown", e => {
  if (!e.isTrusted || e.button !== 0 || !e.isPrimary || e.target.closest("button")) return;
  if (e.target === e.currentTarget) e.preventDefault();
  focusChat();
}, true);
$("#composer").addEventListener("click", e => {
  if (e.isTrusted && !e.target.closest("button") && document.activeElement !== $("#message")) focusChat();
});
$("#message").addEventListener("input", () => {
  grow();
  clearTimeout(draftTimer);
  draftTimer = setTimeout(saveDraft, 180);
});
window.addEventListener("pagehide", () => { if (draftTimer) saveDraft(); });
$("#message").addEventListener("keydown", (e) => {
  if (e.key === "Enter" && !e.shiftKey && !e.isComposing) { e.preventDefault(); send(); }
  if (e.key === "Escape" && !e.repeat && state.running && !state.ask && drawer.inert) stop();
});
$("#new-chat").onclick = () => newChat();

// The sidebar folds away (remembered for next time).
const narrowPanels = matchMedia("(max-width: 1060px)");
function syncChatsButton() {
  const hidden = $("#app").classList.contains("collapsed") ||
    (narrowPanels.matches && $("#app").classList.contains("debug-open"));
  $("#chats").inert = hidden;
  $("#expand").setAttribute("aria-expanded", String(!hidden));
}
narrowPanels.addEventListener("change", syncChatsButton);
function setCollapsed(on) {
  $("#app").classList.toggle("collapsed", on);
  syncChatsButton();
  try { localStorage.setItem("sidebar", on ? "hidden" : "shown"); } catch {}
}
try { setCollapsed(localStorage.getItem("sidebar") === "hidden"); } catch {}
function toggleChats() {
  if (narrowPanels.matches && !drawer.inert) {
    openDrawer("");
    setCollapsed(false);
  } else setCollapsed(!$("#app").classList.contains("collapsed"));
  ($("#chats").inert ? $("#expand") : $("#collapse")).focus();
}
$("#collapse").onclick = $("#expand").onclick = toggleChats;
document.addEventListener("keydown", (e) => {
  if (!(e.ctrlKey || e.metaKey) || $("#app").hidden) return;
  const k = e.key.toLowerCase();
  if (k === "b") { e.preventDefault(); if (!e.repeat) toggleChats(); }
  if (k === "d") { e.preventDefault(); if (!e.repeat) toggleDebug(); }
});
document.querySelectorAll(".nav[data-page]").forEach((b) => (b.onclick = () => openPage(b.dataset.page)));
document.addEventListener("keydown", (e) => {
  if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "n" && !$("#app").hidden) { e.preventDefault(); newChat(); }
});
// Links in replies open in the browser.
document.addEventListener("click", (e) => {
  const a = e.target.closest("a[data-href]");
  if (a) { e.preventDefault(); invoke("open_link", { url: a.dataset.href }).catch((err) => toast(String(err))); }
});

// ── Questions from the twyn ───────────────────────────────────────────────────

function askApproval(ev) {
  $("#ask-summary").textContent = ev.explanation.summary;
  $("#ask-risk").textContent = ev.explanation.level;
  $("#ask-risk").dataset.risk = ev.explanation.risk;
  $("#ask .small").replaceChildren(toolIcon(actionFor(ev.label)[0]), "your twyn asks first");
  state.ask = { kind: "ask", id: ev.id };
  $(".ask-label").textContent = ev.label;
  if (ev.password) $("#ask-summary").append(" · Only authenticate in the system dialog. Never type your password into Twyn.");
  $("#ask-yes").textContent = ev.password ? "Continue to system" : "Allow once";
  $("#ask").hidden = false;
  $("#ask-no").focus();
}

function askRoutine(ev) {
  $("#ask-summary").textContent = "Saves a recurring task";
  $("#ask-risk").textContent = "changes things";
  $("#ask-risk").dataset.risk = "changes";
  state.ask = { kind: "routine", id: ev.id };
  $("#ask .small").replaceChildren(toolIcon("clock"), "set up a routine?");
  $(".ask-label").textContent = `${ev.preview}\n\nRoutines run while Twyn is open. Manage them in Settings → Routines.`;
  $("#ask-yes").textContent = "Save routine";
  $("#ask").hidden = false;
  $("#ask-no").focus();
}

async function reply(approve) {
  const a = state.ask;
  if (!a) return;
  closeAsk();
  if (state.running) act("thinking", "thinking…");
  if (a.kind === "ask") await invoke("answer", { id: a.id, approve });
  else {
    try {
      const saved = await invoke("answer_routine", { id: a.id, approve });
      toast(saved ? "Routine saved · Settings → Routines" : "Routine declined");
      if (saved) refreshOpenRoutines();
    } catch (e) { toast(String(e), 8000); }
  }
}
function closeAsk() {
  const was = !$("#ask").hidden;
  state.ask = null;
  $("#ask").hidden = true;
  // Back to typing, as before the question.
  if (was && state.page === "chat") $("#message").focus();
}
$("#ask-form").onsubmit = (e) => { e.preventDefault(); reply(true); };
$("#ask-no").onclick = () => reply(false);
document.addEventListener("keydown", (e) => { if (e.key === "Escape" && state.ask) reply(false); });

// ── Pages: Me, Settings, Models ───────────────────────────────────────────────

let beforeModels = "chat";
async function openPage(page, category) {
  if (page === "models" && state.page !== "models") beforeModels = state.page;
  if (page === "me") {
    $("#me-text").value = await invoke("me");
    $(".saved-note").textContent = "";
  }
  if (page === "settings") await renderSettings(category);
  if (page === "models") await renderModels();
  show(page);
}
$("#models-back").onclick = () => openPage(beforeModels);

let meTimer = 0;
$("#me-text").addEventListener("input", () => {
  clearTimeout(meTimer);
  $(".saved-note").textContent = "";
  meTimer = setTimeout(async () => {
    try { await invoke("save_me", { content: $("#me-text").value }); $(".saved-note").textContent = "Saved"; }
    catch (e) { $(".saved-note").textContent = `Couldn't save: ${e}`; }
  }, 600);
});

/** An on/off switch for Settings. */
function toggle(on, change, label) {
  const b = h("button", { class: `switch${on ? " on" : ""}`, role: "switch", "aria-checked": String(on), "aria-label": label });
  b.onclick = () => {
    const now = !b.classList.contains("on");
    b.classList.toggle("on", now);
    b.setAttribute("aria-checked", String(now));
    change(now);
  };
  return b;
}

function volumeSlider() {
  const input = h("input", { type: "range", class: "volume", min: 0, max: 100, value: Math.round(sound.prefs.volume * 100), "aria-label": "Volume" });
  input.addEventListener("input", () => sound.setVolume(input.value / 100));
  return input;
}

// ── Performance mode ──────────────────────────────────────────────────────────

/** Performance mode lightens the window's chrome too (style.css, body.lite). */
function applyLite() { document.body.classList.toggle("lite", visuals.lite); }
window.addEventListener("visuals", applyLite);
applyLite();

/** Show the window with or without effects, without changing what the user chose. */
function showLite(on) {
  visuals.lite = on;
  window.dispatchEvent(new Event("visuals"));
}

/** The app's average use over a few seconds, one reading a second (see app_usage). */
async function sampleUsage(ms) {
  await sleep(1000); // let the new look settle
  await invoke("app_usage"); // starts the measuring window
  const readings = [];
  // Each reading covers the time since the one before, so none of the window is missed.
  for (const end = performance.now() + ms; performance.now() < end;) {
    await sleep(1000);
    readings.push(await invoke("app_usage"));
  }
  const mean = (values) => values.length ? values.reduce((a, b) => a + b, 0) / values.length : null;
  return {
    cpu: mean(readings.map((r) => r.cpu)),
    memory: mean(readings.map((r) => r.memory_mb)),
    gpu: readings.every((r) => r.gpu != null) ? mean(readings.map((r) => r.gpu)) : null,
    systemGpu: readings.every(r => r.system_gpu != null) ? mean(readings.map(r => r.system_gpu)) : null,
    webView: readings.every((r) => r.web_view),
  };
}

/** Settings → Display: what performance mode saves on this computer, measured, never guessed. */
async function measureSavings(out, button, liteSwitch) {
  if (state.running) { out.textContent = "Wait until your twyn finishes answering, then measure."; return; }
  const chosen = visuals.lite;
  button.disabled = liteSwitch.disabled = true;
  try {
    out.textContent = "Measuring with effects on…";
    showLite(false);
    const full = await sampleUsage(4000);
    out.textContent = "Measuring in performance mode…";
    showLite(true);
    const lite = await sampleUsage(4000);
    out.textContent = savingsText(full, lite);
  } catch (e) {
    out.textContent = `Couldn't measure: ${e}`;
  } finally {
    showLite(chosen);
    button.disabled = liteSwitch.disabled = false;
    button.textContent = "Test";
  }
}

/** The difference in plain words. Anything not measured is said so, with no number. */
function savingsText(full, lite) {
  const pct = (v) => (v < 1 ? "under 1%" : `${Math.round(v)}%`);
  const cpu = full.cpu - lite.cpu;
  const gpu = full.gpu != null && lite.gpu != null ? full.gpu - lite.gpu : null;
  const memory = full.memory - lite.memory;
  const saved = [];
  if (cpu >= 0.5) saved.push(`${pct(cpu)} of your processor`);
  if (gpu != null && gpu >= 0.5) saved.push(`${pct(gpu)} of your graphics card`);
  if (memory >= 20) saved.push(`${Math.round(memory)} MB of memory`);
  let text = saved.length
    ? `Saves about ${saved.join(" and ").replace(/ and (?=.* and )/, ", ")} right now.`
    : "Makes little difference on this computer right now.";
  text += ` With effects on, this window uses ${pct(full.cpu)} of your processor${full.gpu != null ? ` and ${pct(full.gpu)} of your graphics card` : ""}.`;
  if (full.systemGpu != null && lite.systemGpu != null) {
    text += ` System-wide GPU load averaged ${pct(full.systemGpu)} with effects on and ${pct(lite.systemGpu)} in performance mode. These readings include other apps.`;
  } else if (gpu == null) text += " No per-app GPU reading is available.";
  if (!full.webView || !lite.webView) text += " The window's drawing process wasn't found, so this counts the app alone.";
  return text;
}

function settingRow(title, what, ...controls) {
  return h("div", { class: "row-set" }, h("div", { class: "what" }, h("b", {}, title), what ? h("span", {}, what) : null), ...controls);
}

async function setAutoMode(model, mode) {
  const on = mode !== "safe", unsafe = mode === "unsafe";
  if (on) {
    const check = h("input", { type: "checkbox" });
    const consent = h("label", { class: "auto-consent" }, check, unsafe ? "I accept that Twyn can permanently delete files without asking." : "I understand Twyn can change or overwrite files without asking.");
    const warning = await invoke("auto_warning", { model });
    if (!await confirmDialog(unsafe ? "Turn on Unsafe?" : "Turn on Auto?", warning, "Turn on", consent, () => check.checked)) return false;
  }
  await invoke("set_auto_mode", { model, mode });
  $("#auto-mark").hidden = !on;
  $("#auto-mark").textContent = mode;
  return true;
}

let routineRequest = 0;
function refreshOpenRoutines() {
  const panel = $('.settings-panel[aria-label="Routines"]');
  if (panel && state.page === "settings") refreshRoutines(panel, state.boot.lockdown);
}

async function refreshRoutines(panel, locked) {
  const request = ++routineRequest;
  const current = () => request === routineRequest && panel.getAttribute("aria-label") === "Routines";
  const refresh = () => refreshRoutines(panel, locked);
  const reload = h("button", { onclick: refresh }, "Refresh");
  try {
    const { routines, activity } = await invoke("list_routines");
    if (!current()) return;
    const rows = routines.map(r => {
      const action = r.paused ? "Resume" : "Pause";
      const pause = h("button", { disabled: locked, onclick: () => change(false) }, action);
      const remove = h("button", { class: "danger", disabled: locked, onclick: () => change(true) }, "Delete");
      async function change(deleting) {
        if (deleting && !await confirmDialog("Delete routine?", `${r.label} · ${r.spec}`, "Delete")) return;
        if (panel.getAttribute("aria-label") !== "Routines") return;
        pause.disabled = remove.disabled = true;
        try {
          if (deleting) await invoke("delete_routine", { id: r.id });
          else await invoke("pause_routine", { id: r.id, paused: !r.paused });
        } catch (e) { toast(String(e)); }
        finally { if (panel.getAttribute("aria-label") === "Routines") refresh(); }
      }
      const threshold = r.spec.includes(":");
      const timing = r.paused ? "Paused" : locked ? "Paused in Lockdown"
        : `${threshold ? "Next check" : "Next run"}: ${r.next}`;
      const schedule = r.spec.replace("disk_below_gb:", "Disk below ").replace("ram_below_mb:", "RAM below ")
        + (threshold ? (r.spec.startsWith("disk") ? " GB" : " MB") : "");
      return settingRow(r.label, `${r.action.replace("_", " ")} · ${schedule} · ${timing}`, pause, remove);
    });
    panel.replaceChildren(
      settingRow("Routines", locked ? "Paused in Lockdown." : "Runs while Twyn is open. Times are local.", reload),
      ...(rows.length ? rows : [settingRow("No saved routines", "Ask Twyn to remind you to stretch daily at 9 AM.")]),
      h("h3", {}, "Recent results"),
      ...(activity.length ? activity.map(([at, result]) => settingRow(at, result)) : [h("span", {}, "No runs yet.")])
    );
  } catch (e) {
    if (current()) panel.replaceChildren(settingRow("Couldn’t load routines", String(e), reload));
  }
}

let settingsCategory="General";
async function renderSettings(category=settingsCategory) {
  const s = await invoke("settings");
  const locked = s.lockdown;
  const lock = h("button", { class: `switch${locked ? " on" : ""}`, role: "switch",
    "aria-checked": String(locked), "aria-label": "Lockdown", onclick: () => changeLockdown(!locked) });
  const page = $("#page-settings");
  const name = h("input", { type: "text", value: s.name || "", maxlength: 24, "aria-label": "Your twyn's name" });
  const saveName = async () => {
    try { await invoke("rename", { name: name.value }); showName(name.value.trim()); toast(`Your twyn is now ${name.value.trim()}`); }
    catch (e) { toast(String(e)); }
  };
  name.addEventListener("keydown", (e) => e.key === "Enter" && saveName());
  const auto = h("button", { class: `switch${s.auto_update ? " on" : ""}`, role: "switch", "aria-checked": String(s.auto_update), "aria-label": "Check for updates automatically" });
  auto.onclick = async () => {
    const on = !auto.classList.contains("on");
    await invoke("set_auto_update", { on });
    auto.classList.toggle("on", on);
    auto.setAttribute("aria-checked", String(on));
  };
  const updateText = h("span", {}, updateStatus());
  const mode = h("select", {"aria-label":"Permissions"}, ...["Safe","Auto","Unsafe"].map(label=>h("option",{value:label.toLowerCase()},label)));
  mode.value=s.permission_mode;
  mode.onchange = async () => {
    mode.disabled = true;
    try { if(await setAutoMode(s.model, mode.value)) s.permission_mode=mode.value; }
    catch (e) { toast(String(e)); }
    finally { mode.value=s.permission_mode; mode.disabled = false; mode.focus(); }
  };
  const updateBtn = h("button", { onclick: () => updateAction(updateText, updateBtn) }, state.update?.installable ? "Install" : "Check now");
  mode.disabled = auto.disabled = updateBtn.disabled = locked;
  if (locked) {
    auto.classList.remove("on");
    auto.setAttribute("aria-checked", "false");
    updateText.textContent = "Paused in Lockdown";
  }
  const log = h("div", { class: "changelog", hidden: true });
  log.innerHTML = renderChangelog(s.changelog);
  const report = h("span", {}, "Versions, hardware and recent errors. Never your chats or Me page.");
  const lite = toggle(visuals.lite, (on) => visuals.set(on), "Performance mode");
  const savings = h("span", {role:"status"}, "Reduce glow and motion to use fewer resources.");
  const measure = h("button", { title:"Compare resource use with effects on and off (about 10 seconds)", onclick: () => measureSavings(savings, measure, lite) }, "Test");
  const depths={quick:"Use the first search results.",standard:"Read up to two additional pages.",deep:"Follow up on gaps. Up to 20 searches and 30 automatic page reads."};
  const depthText=h("span",{},locked?"Paused in Lockdown":depths[s.research]);
  const depth=h("select",{"aria-label":"Web research depth",disabled:locked},
    Object.keys(depths).map(d=>h("option",{value:d},d[0].toUpperCase()+d.slice(1))));
  depth.value=s.research;
  depth.onchange=async()=>{
    depth.disabled=true;
    try{await invoke("set_research",{depth:depth.value});s.research=depth.value;depthText.textContent=depths[s.research];}
    catch(e){depth.value=s.research;toast(String(e));}
    finally{depth.disabled=locked;}
  };

  const receipts = h("div", {class:"changelog",hidden:true,"aria-live":"polite"});
  const review = h("button", { "aria-expanded":"false" }, "Review");
  let receiptRequest = 0;
  async function showActivity(unresolved) {
    const version = ++receiptRequest;
    try {
      const rows = await invoke("tool_receipts", {unresolved});
      if (version !== receiptRequest) return;
      receipts.replaceChildren(
        h("p", {}, "An unknown outcome may still be running or may have been interrupted. Check the file or routine before repeating a change. A completed command alone does not prove a change."),
        h("button", {onclick:()=>showActivity(!unresolved)}, unresolved ? "Show recent" : "Unknown outcomes"),
        h("button", {onclick:()=>showActivity(unresolved)}, "Refresh"),
        ...rows.map(line => h("p", {}, line))
      );
      if (!rows.length) receipts.append(h("p", {}, unresolved ? "No unknown outcomes." : "No recorded actions."));
    } catch(e) { if(version === receiptRequest) receipts.textContent = String(e); }
  }
  review.onclick = () => {
    receipts.hidden = !receipts.hidden;
    review.textContent = receipts.hidden ? "Review" : "Hide";
    review.setAttribute("aria-expanded", String(!receipts.hidden));
    if (!receipts.hidden) showActivity(false);
  };
  const groups = {
    General: [
    settingRow("Your twyn's name", null, name, h("button", { onclick: saveName }, "Save")),
    settingRow("Model", s.model_label || "Choose an installed model", h("button", { onclick: () => openPage("models") }, "Change")),
    settingRow("Web research",depthText,depth),
    ],
    Access: [
    settingRow("Lockdown", locked ? "Local models and the Worldpapers HUD stay available. Cloud models, network servers and online features are paused." : "Keep Twyn on this computer. Use local models only.", lock),
    settingRow("Permissions", "Safe asks before commands and writes. Auto runs supported commands and saves files. Unsafe also allows single-file deletion on Unix. Private data, administrator actions, complex commands and Ask rules still require approval.", mode),
    settingRow("Abilities", "Choose which tools your twyn can use.", h("button",{onclick:()=>openDrawer("abilities")},"Manage")),
    settingRow("Tool activity", "Latest 30 requests across chats, grouped by run ID. Includes interrupted actions.", review),
    receipts,
    ],
    Routines: [h("span", { role: "status" }, "Loading routines…")],
    Integrations: [h("span",{role:"status"},"Checking integrations…")],
    "Sound & display": [
    settingRow("Background ambience", "A quiet spaceship hum behind everything.", toggle(sound.prefs.ambience, (on) => sound.setAmbience(on), "Background ambience")),
    settingRow("Touch sounds", "When you tap or grab your twyn.", toggle(sound.prefs.touch, (on) => sound.setTouch(on), "Touch sounds")),
    settingRow("Volume", null, volumeSlider()),
    settingRow("Performance mode", savings, measure, lite),
    settingRow("This computer", s.hardware),
    ],
    Updates: [
    settingRow("Check automatically", "Looks for a new version once a day. Only asks GitHub which version is newest; nothing installs without you.", auto),
    h("div", { class: "row-set" }, h("div", { class: "what" }, h("b", {}, "Update"), updateText), updateBtn),
    settingRow("What's new", `Version ${s.version}`, state.boot.tour.length ? h("button", { onclick: showTour }, "Replay tour") : null, h("button", { onclick: () => (log.hidden = !log.hidden) }, "Release notes")),
    log,
    ],
    Help: [
    settingRow("Send feedback", "Tell us what broke or what you'd like. Opens a form on GitHub.", h("button", { disabled: locked, onclick: () => invoke("feedback").catch((e) => toast(String(e))) }, "Open")),
    h("div", { class: "row-set" }, h("div", { class: "what" }, h("b", {}, "Problem report"), report), h("button", {
      onclick: async () => {
        const [path, copied] = await invoke("problem_report");
        report.textContent = `Saved to ${path}${copied ? " and copied" : ""}. Review the logs for personal details before sharing.`;
      },
    }, "Create")),
    h("h3", { class: "danger" }, "Danger zone"),
    settingRow("Factory reset Twyn", "Erases your chats, Me page, twyns and downloaded models, and starts over as a new user. Nothing else on this computer is touched.", h("button", { class: "danger", onclick: factoryReset }, "Reset")),
    ],
  };
  const nav=h("nav", {class:"settings-nav","aria-label":"Settings categories"});
  const panel=h("section", {class:"settings-panel"});
  function select(label) {
    settingsCategory=label;
    for (const button of nav.children) button.setAttribute("aria-pressed",String(button.textContent===label));
    panel.setAttribute("aria-label",label);
    panel.replaceChildren(...groups[label]);
    if (label === "Routines") refreshRoutines(panel, locked);
    if (label === "Integrations") refreshIntegrations(panel, locked);
    page.scrollTop=0;
  }
  for (const label of Object.keys(groups))
    nav.append(h("button",{onclick:()=>select(label)},label));
  const repo = "https://github.com/realvitali/twyn-desktop";
  const support = h("details", {class:"support-twyn"},
    h("summary", {}, "Support Twyn"),
    h("p", {}, locked ? "Share the project link. GitHub is paused in Lockdown."
      : "Twyn is free and open source. Give it a star on GitHub or share it with a friend."),
    h("button", {disabled:locked, onclick:()=>invoke("open_link",{url:repo}).catch(e=>toast(String(e)))}, "Star on GitHub"),
    h("button", {onclick:async()=>{
      try { await navigator.clipboard.writeText(repo); toast("Project link copied"); }
      catch { $("input",support).hidden=false; $("input",support).select(); }
    }}, "Copy link"),
    h("input",{type:"text",readonly:true,hidden:true,value:repo,"aria-label":"Project link"}));
  support.ontoggle = () => { if (support.open) support.scrollIntoView({block:"nearest"}); };
  page.replaceChildren(h("div",{class:"settings"},h("h2",{},"Settings"),nav,panel,support));
  select(Object.hasOwn(groups,category)?category:"General");
}

function renderChangelog(md) {
  return md.split("\n").filter((l) => !l.startsWith("# ")).map((l) => {
    const t = escapeHtml(l);
    if (l.startsWith("## ")) return `<h4>${t.slice(3)}</h4>`;
    if (l.startsWith("- ")) return `<ul><li>${inline(t.slice(2))}</li></ul>`;
    return t.trim() ? `<p>${inline(t)}</p>` : "";
  }).join("");
}

function updateStatus() {
  const u = state.update;
  if (!u) return `Version ${state.boot?.version || ""}`;
  if (u.checking) return "Checking…";
  if (u.error) return `Couldn't check: ${u.error}`;
  if (u.none) return "You have the newest version.";
  if (u.installing) return `Installing ${u.version}${u.percent != null ? ` · ${u.percent}%` : "…"}`;
  return u.installable ? `${u.version} is out.` : `${u.version} is out. Get it from the releases page.`;
}

async function updateAction(text, btn) {
  const u = state.update;
  if (u && u.version && !u.none && !u.error) {
    if (!u.installable) return invoke("open_link", { url: u.page });
    return installUpdate(text, btn);
  }
  const check = state.update = { checking: true };
  text.textContent = updateStatus();
  try {
    const found = await invoke("check_update");
    if (state.update !== check) return;
    state.update = found ? found : { none: true };
  } catch (e) {
    if (state.update !== check) return;
    state.update = { error: String(e) };
  }
  text.textContent = updateStatus();
  btn.textContent = state.update.installable ? "Install" : state.update.version ? "Open releases" : "Check again";
}

async function installUpdate(text, btn) {
  const update = state.update;
  update.installing = true;
  if (btn) btn.disabled = true;
  const off = await listen("update_progress", ({ payload }) => {
    if (state.update !== update) return;
    update.percent = payload;
    if (text) text.textContent = updateStatus();
  });
  if (text) text.textContent = updateStatus();
  try {
    await invoke("install_update"); // restarts the app when it's done
  } catch (e) {
    if (state.update !== update) return;
    update.installing = false;
    toast(String(e));
    if (btn) btn.disabled = false;
    if (text) text.textContent = updateStatus();
  } finally { off(); }
}

listen("update_available", ({ payload }) => {
  if (state.boot?.lockdown) return;
  state.update = payload;
  const t = $("#toast");
  t.replaceChildren(
    h("span", {}, `Twyn ${payload.version} is out`),
    payload.installable
      ? h("button", { class: "primary", onclick: () => { t.hidden = true; openPage("settings","Updates"); } }, "Update")
      : h("button", { onclick: () => invoke("open_link", { url: payload.page }) }, "See it"),
    h("button", { onclick: () => (t.hidden = true) }, "Later"),
  );
  t.hidden = false;
});

listen("routine_alert", ({ payload }) => {
  if (payload) toast(payload, 8000);
  refreshOpenRoutines();
});

async function reviewServer(url, warning, attempt) {
    const check = h("input", { type: "checkbox" });
    const consent = h("label", { style: "overflow-wrap:anywhere" }, check, ` I trust ${url} with this data.`);
    if (!await confirmDialog("Allow this network server?", warning, "Allow for this session", consent, () => check.checked)) return;
    if (attempt && (state.wake !== attempt || state.boot.lockdown || awake() || state.boot.model !== attempt.model)) return;
    try {
      await invoke("approve_server", { url });
      if (attempt) {
        if (state.wake === attempt && !awake() && state.boot.model === attempt.model && !state.boot.lockdown)
          await reconnect();
        return;
      }
      if (!$("#app").hidden && ["error","asleep"].includes(state.engine.status) &&
          /^(tabbyapi|ollama|lmstudio):/i.test(state.boot.model)) await invoke("retry_setup");
    }
    catch (e) { if (attempt) throw e; toast(String(e), 7000); }
}

async function networkButton(refresh) {
  const { urls, warning } = await invoke("network_servers");
  if (!urls.length) return null;
  return h("button", { onclick: async () => {
    const url = await choices("Network model servers",
      "Saved and possible addresses. Choose one to review before Twyn connects.",
      urls.map((address) => [address, address]));
    if (!url) return;
    await reviewServer(url, warning);
    await refresh();
  } }, "Review network servers…");
}

function modelRow(r, onUse, refresh) {
  const offline = r.current && ["error", "asleep"].includes(state.engine.status);
  const tags = [
    r.current ? (offline ? "offline" : "selected") : null,
    r.recommended ? "recommended" : null,
    r.served_by ? "Receives chat, profile, tool and routine data" : null,
  ].filter(Boolean);
  const action = offline ? h("button", { onclick: () => reconnect() }, "Reconnect")
    : r.current ? h("button", { disabled: true }, awake() ? "In use" : "Selected")
    : h("button", { onclick: onUse }, r.installed ? "Use" : `Download ${r.gb.toFixed(1)} GB`);
  return h("div", { class: `model-row${r.current ? " current" : ""}${r.fits ? "" : " too-big"}` },
    h("div", { class: "what" },
      h("b", {}, r.label, tags.map((t) => h("span", { class: "tag" }, t))),
      h("span", {}, [r.tier && `${r.tier} tier`, r.gb ? `${r.gb.toFixed(1)} GB` : null, r.installed && !r.served_by ? "on this computer" : null, r.fits ? null : "too big for this computer"].filter(Boolean).join(" · ")),
    ),
    action,
    r.installed && !r.current && !r.served_by ? h("button", { class: "del", title: "Remove from this computer", onclick: async () => {
      if (!(await confirmDialog(`Remove ${r.label}?`, `Frees ${r.gb.toFixed(1)} GB. You can download it again later.`, "Remove"))) return;
      await invoke("remove_model", { id: r.id }).catch((e) => toast(String(e)));
      refresh();
    } }, "Remove") : null,
  );
}

async function renderModels() {
  const rows = await invoke("model_list");
  const network = await networkButton(renderModels);
  $("#page-models header p").textContent = state.boot.lockdown
    ? (rows.length ? "Lockdown · local models only." : "Load a model in a local app or turn off Lockdown to download one.")
    : "Smallest first. Twyn marks the ones that fit this computer.";
  $("#network-options").replaceChildren(...(network ? [network] : []));
  $("#page-models .model-list").replaceChildren(...rows.map((r) => modelRow(r, async () => {
    try {
      const selected = await checkCapacity(r);
      if (!selected) return;
      const confirmAuto = !$("#auto-mark").hidden && state.boot.model !== selected.id;
      await invoke("use_model", { id: selected.id });
      state.boot.model = selected.id;
      if (confirmAuto) {
        $("#auto-mark").hidden = true;
        await setAutoMode(selected.id, "auto");
      }
      toast(selected.installed ? `Switching to ${selected.label}` : `Downloading ${selected.label}. You can keep chatting once it's ready.`);
      renderModels();
    } catch (e) { toast(String(e)); }
  }, renderModels)));
}

async function factoryReset() {
  const typed = h("input", { class: "confirm-input", placeholder: "Type RESET", "aria-label": "Type RESET to confirm" });
  const ok = await confirmDialog("Factory reset Twyn?",
    "This erases every chat, your Me page, your twyns and the downloaded models, then starts over as a new user. It can't be undone.",
    "Erase everything", typed, () => typed.value.trim().toUpperCase() === "RESET");
  if (!ok) return;
  try { await invoke("factory_reset"); location.reload(); }
  catch (e) { toast(String(e)); }
}

// ── Small dialogs ─────────────────────────────────────────────────────────────

function confirmDialog(title, text, yes, extra, valid = () => true) {
  return new Promise((resolve) => {
    const before = document.activeElement;
    const done = (v) => { modal.remove(); before.focus(); resolve(v); };
    const yesBtn = h("button", { class: "primary", type: "submit" }, yes);
    const modal = h("div", { class: "modal" },
      h("form", { class: "card glass", onsubmit: (e) => { e.preventDefault(); if (valid()) done(true); } },
        h("h2", {}, title), h("p", { class: "dim" }, text), extra || null,
        h("div", { class: "row" }, h("button", { type: "button", onclick: () => done(false) }, "Cancel"), yesBtn)));
    if (extra) {
      yesBtn.disabled = !valid();
      extra.addEventListener("input", () => (yesBtn.disabled = !valid()));
    }
    modal.addEventListener("keydown", (e) => e.key === "Escape" && done(false));
    document.body.append(modal);
    (extra?.querySelector("input") || extra || yesBtn).focus();
  });
}

let toastTimer = 0;
function toast(text, ms = 4000) {
  const chat = !$("#app").hidden && state.page === "chat";
  const t = chat ? $("#chat-note") : $("#toast");
  $("#chat-note").hidden = $("#toast").hidden = true;
  t.replaceChildren(h("span", {}, text));
  t.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => (t.hidden = true), ms);
}

// ── Start ─────────────────────────────────────────────────────────────────────

(async function start() {
  stars($("#stars"));
  try {
    state.boot = await invoke("boot");
    // Until the user chooses, modest computers start in performance mode.
    if (!visuals.chosen && state.boot.modest) visuals.lite = true;
    applyLite();
    if (state.boot.busy_elsewhere) { $("#elsewhere").hidden = false; return; }
    if (state.boot.fresh) await runIntro();
    else {
      await enterApp(false);
      if (state.boot.show_tour) showTour();
    }
  } catch (e) {
    document.body.append(h("div", { class: "modal" }, h("div", { class: "card glass" }, h("h2", {}, "Twyn couldn't start"), h("p", { class: "dim" }, String(e)))));
  }
})();

// ── Debug ─────────────────────────────────────────────────────────────────────

const drawer = $("#debug");
const toolsButton = $("#expand-tools");
let lastTool = "abilities";
const traces = { cpu: [], gpu: [], vram: [] };
let sampling = false, debugTimer = 0;

function toggleDebug() {
  openDrawer(!drawer.inert && drawer.dataset.tab === "debug" ? "" : "debug");
}

function openDrawer(tab) {
  const open = !!tab;
  drawer.dataset.tab = tab;
  $("#app").classList.toggle("debug-open",open);
  syncChatsButton();
  $(".instruments").hidden = $("#signal").hidden = tab !== "debug";
  $("#abilities").hidden = tab !== "abilities";
  $("#tab-abilities").setAttribute("aria-pressed",String(tab==="abilities"));
  $("#tab-debug").setAttribute("aria-pressed",String(tab==="debug"));
  if (tab==="abilities") renderAbilities();
  drawer.inert = !open;
  toolsButton.setAttribute("aria-expanded", String(open));
  if (open) {
    lastTool = tab;
    $("#signal").textContent = "…";
    $(`#tab-${tab}`).focus();
  } else {
    toolsButton.focus();
  }
  watchDebug();
}
toolsButton.onclick = () => openDrawer(lastTool);
$("#close-debug").onclick = () => openDrawer("");
$("#tab-abilities").onclick = () => openDrawer("abilities");
$("#tab-debug").onclick = () => openDrawer("debug");
document.addEventListener("keydown", e => {
  if (e.key !== "Escape" || e.repeat || $(".modal:not([hidden])")) return;
  if (!drawer.inert) openDrawer("");
  else if (state.page === "models") openPage(beforeModels);
}, true);
document.addEventListener("visibilitychange", watchDebug);

async function watchDebug() {
  clearTimeout(debugTimer);
  if (drawer.dataset.tab !== "debug" || document.hidden) {
    for (const list of Object.values(traces)) list.length = 0;
    return;
  }
  if (sampling) return;
  sampling = true;
  try {
    const data = await invoke("debug_snapshot");
    if (drawer.dataset.tab === "debug" && !document.hidden) {
      renderDebug(data);
    }
  } catch (err) {
    $("#signal").textContent = "Paused";
    $("#signal").title = String(err);
  } finally {
    sampling = false;
    // Performance mode samples less often; a closed drawer doesn't sample at all.
    if (drawer.dataset.tab === "debug" && !document.hidden) debugTimer = setTimeout(watchDebug, visuals.lite ? 3000 : 1000);
  }
}

function push(list, v) { list.push(v); if (list.length > 90) list.shift(); }

/** A history as a soft glowing line, brightening toward now. */
function trace(canvas, values) {
  const dpr = window.devicePixelRatio || 1;
  const w = canvas.clientWidth, hh = canvas.clientHeight;
  canvas.width = w * dpr; canvas.height = hh * dpr;
  const ctx = canvas.getContext("2d");
  ctx.scale(dpr, dpr);
  if (values.length < 2) return;
  const step = w / 89;
  const pts = values.map((v, i) => [w - (values.length - 1 - i) * step, hh - 4 - (Math.min(100, Math.max(0, v)) / 100) * (hh - 10)]);
  const fill = ctx.createLinearGradient(0, 0, 0, hh);
  fill.addColorStop(0, "rgba(159,224,255,0.22)");
  fill.addColorStop(1, "rgba(159,224,255,0)");
  const path = () => {
    ctx.beginPath();
    pts.forEach(([x, y], i) => {
      if (!i) return ctx.moveTo(x, y);
      const [px, py] = pts[i - 1];
      ctx.quadraticCurveTo(px, py, (px + x) / 2, (py + y) / 2);
    });
    ctx.lineTo(...pts.at(-1));
  };
  path();
  ctx.lineTo(pts.at(-1)[0], hh); ctx.lineTo(pts[0][0], hh); ctx.closePath();
  ctx.fillStyle = fill; ctx.fill();
  const line = ctx.createLinearGradient(pts[0][0], 0, w, 0);
  line.addColorStop(0, "rgba(159,224,255,0.2)");
  line.addColorStop(1, "#ffffff");
  path();
  ctx.strokeStyle = line; ctx.lineWidth = 1.6; ctx.shadowColor = "#9fe0ff"; ctx.shadowBlur = 10; ctx.stroke();
  const [x, y] = pts.at(-1);
  ctx.shadowColor = "#ffffff"; ctx.shadowBlur = 12; ctx.fillStyle = "#fff";
  ctx.beginPath(); ctx.arc(x - 2, y, 2.6, 0, Math.PI * 2); ctx.fill();
}

function renderDebug(d) {
  const g = d.gpu, e = d.engine, last = d.last || {};
  const fix = (v, digits = 1) => (Number.isFinite(v) ? v.toFixed(digits) : "—");
  const pct = (used, total) => (used != null && total > 0 ? Math.min(100, (used * 100) / total) : null);
  const shown = (p) => (p == null ? "—" : p > 0 && p < 1 ? "<1%" : `${Math.round(p)}%`);
  // One instrument: LABEL  pct%  ·········✧·····  detail
  const gauge = (label, p, detail) => h("div", { class: "gauge" },
    h("div", { class: "line" }, h("span", { class: "k" }, label), h("b", {}, shown(p)), h("span", { class: "v" }, detail)),
    h("div", { class: "track" }, p == null ? null : h("i", { style: `width:${p}%` }, h("em", {}, "✧"))));
  const note = (text) => h("p", { class: "note" }, text);
  const parts = [];
  if (g) {
    push(traces.gpu, g.load);
    const chart = h("canvas", { class: "trace", "aria-label": "Graphics card load" });
    parts.push(h("div", { class: "gauge" },
      h("div", { class: "line" }, h("span", { class: "k" }, "GPU"), h("b", {}, `${Math.round(g.load)}%`), h("span", { class: "v" }, g.name)),
      chart));
    if (g.total > 0) parts.push(note(`${g.temp}  ·  ${g.power}`), gauge("VRAM", pct(g.used, g.total), `${fix(g.used / 1024)} / ${fix(g.total / 1024)} GiB`));
    if (g.free != null) parts.push(note(`${fix(g.free / 1024, 2)} GiB free`));
    requestAnimationFrame(() => trace(chart, traces.gpu));
  } else {
    traces.gpu.length = 0;
  }
  parts.push(gauge("CPU", d.cpu, d.cpu_name || ""));
  parts.push(gauge("RAM", pct(d.ram_used_gb, d.ram_total_gb), `${fix(d.ram_used_gb)} / ${fix(d.ram_total_gb)} GiB`));
  if (d.disk_total_gb) {
    const used = d.disk_total_gb - d.disk_free_gb;
    parts.push(gauge("DISK", pct(used, d.disk_total_gb), `${fix(used, 0)} / ${fix(d.disk_total_gb, 0)} GiB`));
  }
  parts.push(h("div", { class: "model" },
    h("b", {}, e ? e.label.replace(` · ${e.runs_on}`, "") : "no model running"),
    h("span", {}, e ? [e.runs_on, e.drafting ? "drafting" : null].filter(Boolean).join("  ·  ") : state.engine.stage || "")));
  if (e) {
    parts.push(gauge("CTX", pct(d.context_used, e.context), `${(d.context_used ?? 0).toLocaleString("en-US").replace(/,/g, " ")} / ${e.context} tok`));
    const speed = last.predicted_per_second, cached = last.cache_n;
    const elapsed = state.live?.firstText ? (performance.now()-state.live.firstText)/1000 : 0;
    const rate = elapsed > .25 ? `${fix(Array.from(state.live.text).length / elapsed,0)} chars/s`
      : speed ? `${fix(speed)} tok/s` : d.running ? "Waiting for text" : "— tok/s";
    parts.push(note([
      rate,
      cached != null ? `${cached} cached` : null,
      d.first_word_ms != null ? `first word ${fix(d.first_word_ms / 1000, 2)}s` : null,
    ].filter(Boolean).join("  ·  ")));
  }
  $("#readings").replaceChildren(...parts);
  $("#signal").textContent = d.running ? "thinking" : d.setting_up ? "loading" : e ? "idle" : "off";
  $("#signal").className = d.running ? "busy" : "";
  const row = (k, v) => h("div", { class: "line" }, h("span", { class: "k" }, k), h("span", { class: "v" }, v));
  $("#system-info").replaceChildren(row("hardware", d.hardware), row("data", d.data_dir),
    ...(g ? [] : [row("graphics", "live readings aren't available on this computer yet")]),
    row("replies", `${d.requests}${d.errors ? ` · ${d.errors} failed` : ""}`),
    ...(e ? [row("address", e.url)] : []));
  const log = $("#debug .log");
  const lines = d.log.join("\n") || "Tool calls and retries appear here.";
  if (log.textContent !== lines) log.textContent = lines;
}
