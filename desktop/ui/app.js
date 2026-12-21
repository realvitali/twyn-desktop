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
  live: null, // streamed prose and tool events stay separate
  pending: "", // what the user just sent, shown until the reply is saved
  engine: { status: "idle", stage: "", percent: null, error: "" },
  page: "chat",
  ask: null,
  update: null,
};

// ── Engine status (sidebar and first run) ────────────────────────────────────

listen("setup", ({ payload }) => {
  state.engine = { status: "loading", stage: payload.stage, percent: payload.percent, error: "" };
  showEngine();
});
// The chosen model's server isn't answering (Twyn keeps knocking and connects when it's back).
listen("asleep", ({ payload }) => {
  state.engine = { status: "asleep", stage: "", percent: null, error: payload };
  showEngine();
});
listen("ready", ({ payload }) => {
  state.engine = { status: "ready", stage: "", percent: 100, error: "", model: payload };
  showEngine();
  // A different model can mean a different body.
  if (!$("#app").hidden) invoke("look_now").then(showLook);
  if (state.running) act("thinking", "thinking…");
});
listen("setup_error", ({ payload }) => {
  state.engine = { status: "error", stage: "", percent: null, error: payload };
  showEngine();
});

function showEngine() {
  const e = state.engine;
  const status = $(".status");
  status.className = `status ${e.status}`;
  $(".status-text").textContent =
    e.status === "ready" ? "ready" :
    e.status === "error" ? "couldn't start · Settings" :
    e.status === "asleep" ? "asleep" :
    e.status === "loading" ? `${e.stage.toLowerCase()}${e.percent != null ? ` ${e.percent}%` : "…"}` : "";
  // The body rests the way the engine really is, and its words say so.
  resting();
  const line = $("#live .waking");
  if (line) fillWaking(line);
  // First run: the progress under the name field.
  const setup = $("#naming .setup");
  if (!setup) return;
  $(".setup-stage", setup).textContent =
    e.status === "ready" ? "Your twyn is awake." : e.status === "loading" ? e.stage : "";
  const bar = $(".bar", setup);
  bar.classList.toggle("indeterminate", e.status === "loading" && e.percent == null);
  $("i", bar).style.width = `${e.status === "ready" ? 100 : e.percent || 0}%`;
  $(".setup-error", setup).hidden = e.status !== "error";
  $(".setup-error span", setup).textContent = e.error;
  updateWake();
}

// ── First run ─────────────────────────────────────────────────────────────────

const intro = { data: null, pick: 0, stops: [], skip: null };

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
  $("#machine .found").textContent = `Twyn found ${d.choices.length} twyns that fit. Choose yours.`;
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
  intro.pick = Math.max(0, d.choices.findIndex((c) => c.id === d.recommended));
  d.choices.forEach((c, i) => {
    const canvas = h("canvas");
    const card = h("div", { class: "card-choice", tabindex: 0, style: `--c:${c.color || "#cfd6dd"}`, onclick: () => select(i), ondblclick: choose },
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
  if (!$("#choose").classList.contains("on")) return;
  const n = intro.data.choices.length;
  if (e.key === "ArrowRight") select((intro.pick + 1) % n);
  if (e.key === "ArrowLeft") select((intro.pick + n - 1) % n);
  if (e.key === "Enter") choose();
});
$("#pick").onclick = () => choose();

async function choose(model) {
  const c = model || intro.data.choices[intro.pick];
  intro.stops.forEach((s) => s());
  intro.stops = [];
  state.engine = { status: "loading", stage: "Starting", percent: null, error: "" };
  stage("naming");
  intro.stops.push(glass($("#naming .chosen-shape"), { shape: c.shape || "icosahedron", color: c.color || "#9fe0ff", speed: 0.45, zoom: 0.9 }).stop);
  $("#naming-title").textContent = c.title ? `${c.title} · ${c.label}` : c.label;
  $("#name-input").value = "";
  showEngine();
  setTimeout(() => $("#name-input").focus(), 400);
  try { await invoke("use_model", { id: c.id }); }
  catch (e) { state.engine = { status: "error", error: String(e) }; showEngine(); }
}

// 5. Name it while it downloads; wake it once both are done.
function updateWake() {
  const named = $("#name-input").value.trim().length > 0;
  $("#wake").disabled = !(named && state.engine.status === "ready");
  $("#wake").textContent = state.engine.status === "ready" || !named ? "Wake up" : "Waking up when it's ready…";
}
$("#name-input").addEventListener("input", updateWake);
$("#name-form").onsubmit = (e) => { e.preventDefault(); if (!$("#wake").disabled) wake(); };
$("#wake").onclick = wake;
$("#retry").onclick = () => invoke("retry_setup");
$("#back-to-choose").onclick = async () => { await invoke("cancel_setup"); showChoices(); };
$("#manual").onclick = () => pickManually();

async function wake() {
  try {
    await invoke("finish_intro", { name: $("#name-input").value });
  } catch (e) { return toast(String(e)); }
  intro.stops.forEach((s) => s());
  $("#intro").hidden = true;
  await enterApp(true);
}

/** Every model, for people who know what they want. */
async function pickManually() {
  const rows = await invoke("model_list");
  const close = () => modal.remove();
  const modal = h("div", { class: "modal", onclick: (e) => e.target === modal && close() },
    h("div", { class: "card glass", style: "width:min(760px,calc(100% - 40px));max-height:80vh;overflow-y:auto" },
      h("h2", {}, "All models"),
      h("p", { class: "dim" }, "Twyn's suggestions are tuned to this computer. A model that doesn't fit will be slow or won't start."),
      rows.map((r) => modelRow(r, async () => { close(); await choose({ id: r.id, label: r.label }); })),
      h("div", { class: "row" }, h("button", { onclick: close }, "Back")),
    ));
  document.body.append(modal);
}

// ── The app ───────────────────────────────────────────────────────────────────

async function enterApp(greet) {
  $("#app").hidden = false;
  state.boot = await invoke("boot");
  showLook(state.boot);
  const chats = await refreshChats();
  if (greet || !chats.length) await newChat();
  else await openChat(chats[0].id);
}

/** "48m ago", as on the terminal app's home screen. */
function ago(seconds) {
  const s = Math.max(0, Date.now() / 1000 - seconds);
  if (s < 60) return "now";
  if (s < 3600) return `${Math.floor(s / 60)}m ago`;
  if (s < 86400) return `${Math.floor(s / 3600)}h ago`;
  return `${Math.floor(s / 86400)}d ago`;
}

async function refreshChats() {
  const chats = await invoke("chats");
  const nav = $(".chat-list");
  // Redraw only when the list itself changed (a new chat, a title, the order, the open one).
  const key = JSON.stringify([state.chat?.id, ago(Date.now() / 1000), chats.map((c) => [c.id, c.title, ago(c.updated)])]);
  if (nav.dataset.key === key) return chats;
  nav.dataset.key = key;
  nav.replaceChildren(...chats.map((c) => h("div", {
      class: `chat-item${state.chat && c.id === state.chat.id ? " on" : ""}`,
      onclick: () => openChat(c.id),
    },
    h("span", { class: "title" }, c.title),
    h("span", { class: "when" }, ago(c.updated)),
    h("button", { class: "del", title: "Delete chat", "aria-label": "Delete chat", onclick: (e) => { e.stopPropagation(); deleteChat(c.id, c.title); } }, "×"),
  )));
  return chats;
}

function show(page) {
  state.page = page;
  document.querySelectorAll("main .page").forEach((p) => (p.hidden = p.id !== `page-${page}`));
  document.querySelectorAll(".nav").forEach((b) => b.classList.toggle("on", b.dataset.page === page));
}

async function openChat(id) {
  if (state.running && state.chat && state.chat.id !== id) return toast("Your twyn is still answering. Stop it first.");
  state.chat = await invoke("open_chat", { id });
  show("chat");
  renderChat();
  refreshChats();
  $("#message").focus();
}

async function newChat() {
  if (state.running) return toast("Your twyn is still answering. Stop it first.");
  state.chat = await invoke("new_chat");
  startLive();
  show("chat");
  renderChat();
  refreshChats();
  $("#message").focus();
  try { await invoke("greet", { chat: state.chat.id }); }
  catch (e) { dropLive(); finishRun(); toast(String(e)); }
}

async function deleteChat(id, title) {
  if (!(await confirmDialog(`Delete “${title}”?`, "The chat is erased from this computer.", "Delete"))) return;
  if (state.running && state.chat?.id === id) await stop();
  await invoke("delete_chat", { id });
  const chats = await refreshChats();
  if (state.chat?.id === id) {
    if (chats.length) openChat(chats[0].id);
    else newChat();
  }
}

/** The twyn's name, model and glass body in the chat header. */
function showLook(look) {
  $(".twyn-name").textContent = look.name || "Twyn";
  $(".twyn-name-side").textContent = look.name || "";
  $(".model-label").textContent = look.model_label;
  const key = `${look.shape} ${look.color}`;
  if (state.bodyKey === key) return;
  state.body?.stop();
  // A fresh canvas: a WebGL canvas can't be reused once its context is released.
  const old = $(".twyn-glass"), canvas = h("canvas", { class: "twyn-glass", "aria-hidden": "true" });
  old.replaceWith(canvas);
  state.body = glass(canvas, { shape: look.shape, color: look.color, speed: 0.5, zoom: 0.75 });
  state.bodyKey = key;
  // A new body picks up what the old one was doing.
  const doing = state.doing;
  state.doing = null;
  if (doing) act(...doing.split("\n"));
}

/** Whether the model can answer right now. */
const awake = () => state.engine.status === "ready";

/**
 * What the body shows while it isn't busy with a tool: asleep (light out) or waking (light
 * rising with the engine's real progress) until its model can answer; then thinking or idle.
 */
function resting() {
  const e = state.engine;
  if (e.status === "asleep" || e.status === "error") act("asleep", "asleep");
  else if (e.status === "loading") {
    act("waking", "waking up");
    if (e.percent != null) state.body?.wake?.(e.percent / 100);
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
  state.running = true;
  state.body?.busy(true);
  state.live = { text: "", lines: [], host: "", waiting: false };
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
    case "memory": return ["memory", "remembered"];
    case "routine": return ["memory", "saving a routine"];
    default: return ["thinking", "working…"];
  }
}

/** Draw a whole chat: only when one is opened. New messages are added one at a time. */
function renderChat() {
  const box = $(".messages");
  const parts = [];
  for (const [said, reply] of state.chat.turns) {
    if (said) parts.push(userMsg(said));
    parts.push(twynMsg(reply));
  }
  if (state.pending) parts.push(userMsg(state.pending, true));
  if (state.live) parts.push(liveMsg());
  box.replaceChildren(...parts);
  box.scrollTop = box.scrollHeight;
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

listen("run", ({ payload }) => {
  const { chat, event } = payload;
  if (!state.chat || chat !== state.chat.id) {
    if (event.kind === "done" || event.kind === "failed") { state.running = false; state.live = null; setComposer(); refreshChats(); }
    return;
  }
  if (!state.live) startLive();
  switch (event.kind) {
    case "waiting": state.live.waiting = true; resting(); updateLive(); break;
    case "reply":
      if (event.text.trim()) { state.body?.speak(); act("idle", ""); }
      state.live.waiting = false; state.live.text += event.text; updateLive(); break;
    case "clear": state.live.text = ""; act("thinking", "thinking…"); updateLive(); break;
    case "step":
      state.live.lines.push(event.line);
      state.live.host = "";
      state.live.waiting = false;
      updateLive(); timeActivity();
      break;
    case "tool":
      if (event.phase === "start") act(...toolActivity(event));
      else act("thinking", "thinking…");
      if (event.tool === "memory" && event.phase === "done") {
        state.body?.strike();
        toast(`${$(".twyn-name").textContent} will remember that`);
        $("#toast").prepend(toolIcon("memory"));
      }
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
      dropLive();
      finishRun();
      if (said) { $("#message").value = said; grow(); }
      $(".messages").append(h("p", { class: "note-line" }, `${event.message}. Your message is back in the box to try again.`));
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
  if (!text || state.running || !state.chat) return;
  box.value = "";
  grow();
  state.pending = text;
  startLive();
  const list = $(".messages");
  list.append(userMsg(text, true), liveMsg());
  list.scrollTop = list.scrollHeight;
  try { await invoke("send", { chat: state.chat.id, message: text }); }
  catch (e) { dropLive(); state.pending = ""; finishRun(); box.value = text; toast(String(e)); }
}

async function stop() {
  await invoke("stop");
  const said = state.pending;
  dropLive();
  finishRun();
  if (said) $("#message").value = said;
}

function setComposer() {
  const btn = $("#send-btn");
  btn.classList.toggle("stop", state.running);
  btn.textContent = state.running ? "■" : "↑";
  btn.setAttribute("aria-label", state.running ? "Stop" : "Send");
}

function grow() {
  const box = $("#message");
  box.style.height = "auto";
  box.style.height = `${Math.min(box.scrollHeight, 200)}px`;
}

$("#composer").onsubmit = (e) => { e.preventDefault(); state.running ? stop() : send(); };
$("#message").addEventListener("input", grow);
$("#message").addEventListener("keydown", (e) => {
  if (e.key === "Enter" && !e.shiftKey && !e.isComposing) { e.preventDefault(); if (!state.running) send(); }
});
$("#new-chat").onclick = () => newChat();

// The sidebar folds away (remembered for next time).
function setCollapsed(on) {
  $("#app").classList.toggle("collapsed", on);
  try { localStorage.setItem("sidebar", on ? "hidden" : "shown"); } catch {}
}
try { setCollapsed(localStorage.getItem("sidebar") === "hidden"); } catch {}
$("#collapse").onclick = () => setCollapsed(true);
$("#expand").onclick = () => setCollapsed(false);
document.addEventListener("keydown", (e) => {
  if (!(e.ctrlKey || e.metaKey) || $("#app").hidden) return;
  const k = e.key.toLowerCase();
  if (k === "b") { e.preventDefault(); setCollapsed(!$("#app").classList.contains("collapsed")); }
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
  $("#ask .small").replaceChildren(toolIcon(actionFor(ev.label)[0]), "your twyn asks first");
  state.ask = { kind: "ask", id: ev.id };
  $(".ask-label").textContent = ev.label;
  $("#ask-password").hidden = !ev.password;
  $("#ask-password").value = "";
  $("#ask-yes").textContent = "Allow";
  $("#ask").hidden = false;
  (ev.password ? $("#ask-password") : $("#ask-yes")).focus();
}

function askRoutine(ev) {
  state.ask = { kind: "routine", id: ev.id };
  $("#ask .small").replaceChildren(toolIcon("clock"), "set up a routine?");
  $(".ask-label").textContent = `${ev.message}\n\nWhen: ${ev.when}\nDoes: ${ev.action}\n\nRoutines run while Twyn is open.`;
  $("#ask-password").hidden = true;
  $("#ask-yes").textContent = "Save routine";
  $("#ask").hidden = false;
  $("#ask-yes").focus();
}

async function reply(approve) {
  const a = state.ask;
  if (!a) return;
  closeAsk();
  if (state.running) act("thinking", "thinking…");
  if (a.kind === "ask") await invoke("answer", { id: a.id, approve, password: $("#ask-password").value || null });
  else {
    const saved = await invoke("answer_routine", { id: a.id, approve }).catch((e) => toast(String(e)));
    if (saved) toast("Routine saved");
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

async function openPage(page) {
  if (page === "me") {
    $("#me-text").value = await invoke("me");
    $(".saved-note").textContent = "";
  }
  if (page === "settings") await renderSettings();
  if (page === "models") await renderModels();
  show(page);
}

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
    button.textContent = "Measure again";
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
  if (gpu == null) text += " Graphics card use can't be measured on this computer.";
  if (!full.webView || !lite.webView) text += " The window's drawing process wasn't found, so this counts the app alone.";
  return text;
}

function settingRow(title, what, ...controls) {
  return h("div", { class: "row-set" }, h("div", { class: "what" }, h("b", {}, title), what ? h("span", {}, what) : null), ...controls);
}

async function renderSettings() {
  const s = await invoke("settings");
  const page = $("#page-settings");
  const name = h("input", { type: "text", value: s.name || "", maxlength: 24, "aria-label": "Your twyn's name" });
  const saveName = async () => {
    try { await invoke("rename", { name: name.value }); $(".twyn-name").textContent = name.value.trim(); toast(`Your twyn is now ${name.value.trim()}`); }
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
  const updateBtn = h("button", { onclick: () => updateAction(updateText, updateBtn) }, state.update?.installable ? "Install" : "Check now");
  const log = h("div", { class: "changelog", hidden: true });
  log.innerHTML = renderChangelog(s.changelog);
  const report = h("span", {}, "Versions, hardware and recent errors. Never your chats or Me page.");
  const lite = toggle(visuals.lite, (on) => visuals.set(on), "Performance mode");
  const savings = h("span", {}, "Measures this window with effects on and off, about 10 seconds.");
  const measure = h("button", { onclick: () => measureSavings(savings, measure, lite) }, "Measure");

  page.replaceChildren(h("div", { class: "settings" },
    h("h2", {}, "Settings"),
    settingRow("Your twyn's name", null, name, h("button", { onclick: saveName }, "Save")),
    settingRow("Model", s.model_label, h("button", { onclick: () => openPage("models") }, "Change")),
    settingRow("Me", "Your name, interests, and what your twyns know about you", h("button", { onclick: () => openPage("me") }, "Open")),
    settingRow("This computer", s.hardware),
    h("h3", {}, "Sound"),
    settingRow("Background ambience", "A quiet spaceship hum behind everything.", toggle(sound.prefs.ambience, (on) => sound.setAmbience(on), "Background ambience")),
    settingRow("Touch sounds", "When you tap or grab your twyn.", toggle(sound.prefs.touch, (on) => sound.setTouch(on), "Touch sounds")),
    settingRow("Volume", null, volumeSlider()),
    h("h3", {}, "Display"),
    settingRow("Performance mode", "Fewer visual effects for slower computers: no glow, still stars, gentler animation.", lite),
    h("div", { class: "row-set" }, h("div", { class: "what" }, h("b", {}, "What it saves here"), savings), measure),
    h("h3", {}, "Updates"),
    settingRow("Check automatically", "Looks for a new version once a day. Only asks GitHub which version is newest; nothing installs without you.", auto),
    h("div", { class: "row-set" }, h("div", { class: "what" }, h("b", {}, "Update"), updateText), updateBtn),
    settingRow("What's new", `Version ${s.version}`, h("button", { onclick: () => (log.hidden = !log.hidden) }, "Release notes")),
    log,
    h("h3", {}, "Help"),
    settingRow("Send feedback", "Tell us what broke or what you'd like. Opens a form on GitHub.", h("button", { onclick: () => invoke("feedback").catch((e) => toast(String(e))) }, "Open")),
    h("div", { class: "row-set" }, h("div", { class: "what" }, h("b", {}, "Problem report"), report), h("button", {
      onclick: async () => {
        const [path, copied] = await invoke("problem_report");
        report.textContent = `Saved to ${path}${copied ? " and copied" : ""}. Attach it to an issue on github.com/realvitali/twyn-desktop.`;
      },
    }, "Create")),
    h("h3", { class: "danger" }, "Danger zone"),
    settingRow("Factory reset Twyn", "Erases your chats, Me page, twyns and downloaded models, and starts over as a new user. Nothing else on this computer is touched.", h("button", { class: "danger", onclick: factoryReset }, "Reset")),
  ));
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
  state.update = { checking: true };
  text.textContent = updateStatus();
  try {
    const found = await invoke("check_update");
    state.update = found ? found : { none: true };
  } catch (e) { state.update = { error: String(e) }; }
  text.textContent = updateStatus();
  btn.textContent = state.update.installable ? "Install" : state.update.version ? "Open releases" : "Check again";
}

async function installUpdate(text, btn) {
  state.update.installing = true;
  if (btn) btn.disabled = true;
  const off = await listen("update_progress", ({ payload }) => {
    state.update.percent = payload;
    if (text) text.textContent = updateStatus();
  });
  if (text) text.textContent = updateStatus();
  try {
    await invoke("install_update"); // restarts the app when it's done
  } catch (e) {
    state.update.installing = false;
    toast(String(e));
    if (btn) btn.disabled = false;
    if (text) text.textContent = updateStatus();
  } finally { off(); }
}

listen("update_available", ({ payload }) => {
  state.update = payload;
  const t = $("#toast");
  t.replaceChildren(
    h("span", {}, `Twyn ${payload.version} is out`),
    payload.installable
      ? h("button", { class: "primary", onclick: () => { t.hidden = true; openPage("settings"); } }, "Update")
      : h("button", { onclick: () => invoke("open_link", { url: payload.page }) }, "See it"),
    h("button", { onclick: () => (t.hidden = true) }, "Later"),
  );
  t.hidden = false;
});

listen("routine_alert", ({ payload }) => payload && toast(payload, 8000));

function modelRow(r, onUse) {
  const tags = [
    r.current ? "in use" : null,
    r.recommended ? "recommended" : null,
    r.served_by ? `via ${r.served_by}` : null,
  ].filter(Boolean);
  const action = r.current ? h("button", { disabled: true }, "In use")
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
      renderModels();
    } }, "Remove") : null,
  );
}

async function renderModels() {
  const rows = await invoke("model_list");
  $("#page-models .model-list").replaceChildren(...rows.map((r) => modelRow(r, async () => {
    try {
      await invoke("use_model", { id: r.id });
      state.boot.model = r.id;
      $(".model-label").textContent = r.label;
      toast(r.installed ? `Switching to ${r.label}` : `Downloading ${r.label}. You can keep chatting once it's ready.`);
      renderModels();
    } catch (e) { toast(String(e)); }
  })));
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
    const done = (v) => { modal.remove(); resolve(v); };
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
    (extra || yesBtn).focus();
  });
}

let toastTimer = 0;
function toast(text, ms = 4000) {
  const t = $("#toast");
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
    else await enterApp(false);
  } catch (e) {
    document.body.append(h("div", { class: "modal" }, h("div", { class: "card glass" }, h("h2", {}, "Twyn couldn't start"), h("p", { class: "dim" }, String(e)))));
  }
})();

// ── Debug ─────────────────────────────────────────────────────────────────────

const drawer = $("#debug");
const debugButtons = document.querySelectorAll('[aria-controls="debug"]');
const traces = { cpu: [], gpu: [], vram: [] };
let sampling = false, debugTimer = 0;

function toggleDebug() {
  const open = $("#app").classList.toggle("debug-open");
  drawer.inert = !open;
  debugButtons.forEach(b => b.setAttribute("aria-expanded", String(open)));
  if (open) {
    $("#signal").textContent = "…";
    $("#close-debug").focus();
  } else {
    const visible = [...debugButtons].reverse().find(b => b.offsetWidth && !b.closest(".collapsed .side"));
    visible?.focus();
  }
  watchDebug();
}
for (const button of debugButtons) button.onclick = toggleDebug;
$("#close-debug").onclick = toggleDebug;
document.addEventListener("keydown", e => {
  if (e.key === "Escape" && !e.repeat && !drawer.inert && !$(".modal:not([hidden])")) toggleDebug();
}, true);
document.addEventListener("visibilitychange", watchDebug);

async function watchDebug() {
  clearTimeout(debugTimer);
  if (drawer.inert || document.hidden) {
    for (const list of Object.values(traces)) list.length = 0;
    return;
  }
  if (sampling) return;
  sampling = true;
  try {
    const data = await invoke("debug_snapshot");
    if (!drawer.inert && !document.hidden) {
      renderDebug(data);
    }
  } catch (err) {
    $("#signal").textContent = "Paused";
    $("#signal").title = String(err);
  } finally {
    sampling = false;
    // Performance mode samples less often; a closed drawer doesn't sample at all.
    if (!drawer.inert && !document.hidden) debugTimer = setTimeout(watchDebug, visuals.lite ? 3000 : 1000);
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
      chart), note(`${g.temp}  ·  ${g.power}`));
    parts.push(gauge("VRAM", pct(g.used, g.total), `${fix(g.used / 1024)} / ${fix(g.total / 1024)} GiB`));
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
    parts.push(note([
      speed ? `${fix(speed)} tok/s` : "— tok/s",
      cached != null ? `${cached} cached` : null,
      d.first_word_ms != null ? `first word ${fix(d.first_word_ms / 1000, 2)}s` : null,
    ].filter(Boolean).join("  ·  ")));
  }
  $("#readings").replaceChildren(...parts);
  $("#signal").textContent = d.running ? "thinking" : d.setting_up ? "loading" : e ? "idle" : "off";
  $("#signal").className = d.running ? "busy" : "";
  const row = (k, v) => h("div", { class: "line" }, h("span", { class: "k" }, k), h("span", { class: "v" }, v));
  $("#system-info").replaceChildren(row("hardware", d.hardware), row("data", d.data_dir),
    row("replies", `${d.requests}${d.errors ? ` · ${d.errors} failed` : ""}`),
    ...(e ? [row("address", e.url)] : []));
  const log = $("#debug .log");
  const lines = d.log.join("\n") || "Tool calls and retries appear here.";
  if (log.textContent !== lines) log.textContent = lines;
}
