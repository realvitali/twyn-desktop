"use strict";

// Only static artwork goes into SVG. File names, commands and sites are text nodes.
const symbols = {
  search: '<circle cx="10.5" cy="10.5" r="6.5"/><path d="M15.5 15.5L21 21"/>',
  page: '<path d="M4 4h16v16H4zM4 8h16"/><path class="scan" d="M7 12h10M7 16h6"/>',
  read: '<path d="M5 2h9l5 5v15H5zM14 2v5h5M8 10h8M8 14h8M8 18h5"/><path class="scan" d="M3 8h18"/>',
  write: '<path d="M18 3l3 3-12 12-4 1 1-4zM15 6l3 3"/><path class="ink" d="M4 22h16"/>',
  command: '<path d="M3 5h18v14H3zM7 9l3 3-3 3"/><path class="cursor" d="M13 15h4"/>',
  clock: '<circle cx="12" cy="12" r="10"/><path class="hand" d="M12 5v7l4 2"/>',
  memory: '<path class="cursor" d="M12 2l3 7 7 3-7 3-3 7-3-7-7-3 7-3z"/>',
  task: '<circle class="hand" cx="12" cy="12" r="9" stroke-dasharray="40 17"/>',
  error: '<circle cx="12" cy="12" r="9"/><path d="M12 7v6m0 3v.2"/>',
};

function actionFor(label) {
  if (label.startsWith("Searched:")) return ["search", "Searching the web", "Searched the web"];
  if (label.startsWith("Opened ")) return ["page", "Reading a web page", "Read a web page"];
  if (label.startsWith("Run:")) return ["command", "Running a command", "Ran a command"];
  if (label.startsWith("Routine")) return ["clock", "Saving a routine", "Routine saved"];
  if (label.startsWith("Remembered:")) return ["memory", "Saving a memory", "Memory saved"];
  const file = /^(Read|Write) (.+)/.exec(label);
  if (!file) return ["task", "Working", "Activity"];
  const name = file[2].replace(/ \(\d+ bytes\)$/, "").split(/[\\/]/).pop() || "a file";
  return file[1] === "Read" ? ["read", `Reading ${name}`, `Read ${name}`] : ["write", `Writing ${name}`, `Wrote ${name}`];
}

function toolIcon(key) {
  const icon = h("span", { class: "tool-icon", "aria-hidden": true });
  icon.innerHTML = `<svg viewBox="0 0 24 24">${symbols[key]}</svg>`;
  return icon;
}

// A single disclosure per turn, even for a long sequence of calls.
function activityRow() {
  return h("details", { class: "activity", hidden: true },
    h("summary", {}, h("span", { class: "action-name" }), h("span", { class: "elapsed" })),
    h("div", { class: "activity-lines" }));
}

function showActivity(row, lines, running, host = "") {
  row.hidden = !lines.length;
  if (row.hidden) return;
  const starts = lines.filter(l => l.startsWith("› "));
  const errors = lines.filter(l => /^[✗!] /.test(l));
  const last = lines.at(-1);
  const active = running && last.startsWith("› ");
  const [icon, doing, done] = actionFor(starts.at(-1)?.slice(2) || last.slice(2));
  let title = starts.length > 1 ? `${starts.length} actions` : done;
  if (last.startsWith("› ")) title = "Action interrupted";
  if (errors.length) {
    title = errors.at(-1).startsWith("✗ Declined:") ? "Permission declined" : "Action needs attention";
    if (errors.at(-1).startsWith("! ")) title = errors.at(-1).slice(2);
  }
  if (active) title = host ? `Reading ${host}` : doing;
  const summary = $("summary", row);
  if (row.dataset.step !== String(lines.length)) {
    row.dataset.step = String(lines.length);
    $(".activity-lines", row).textContent = lines.join("\n");
    $(".elapsed", row).textContent = "";
    row.dataset.start = String(performance.now());
    $(".tool-icon", row)?.remove();
    summary.prepend(toolIcon(errors.length && !active ? "error" : icon));
  }
  row.classList.toggle("working", active);
  row.classList.toggle("attention", !!errors.length && !active);
  $(".action-name", row).textContent = title;
}

// Older chats share the terminal's text format. Keep fenced examples intact.
function splitHistory(text) {
  const lines = [], words = [];
  let fence = false, command = false;
  for (const line of text.split("\n")) {
    // Shell commands can span several lines before the result marker.
    if (command && !/^[›✓✗!] /.test(line)) {
      lines[lines.length - 1] += `\n${line}`;
      continue;
    }
    command = !fence && line.startsWith("› Run:");
    if (/^\s*(```|~~~)/.test(line)) fence = !fence;
    if (!fence && /^[›✓✗!] /.test(line)) lines.push(line);
    else words.push(line);
  }
  return { lines, text: words.join("\n") };
}

let elapsedTimer;

function timeActivity() {
  clearTimeout(elapsedTimer);
  const row = $("#live .activity.working");
  if (!row) return;
  const seconds = Math.floor((performance.now() - Number(row.dataset.start)) / 1000);
  if (seconds >= 2) $(".elapsed", row).textContent = `${seconds}s`;
  elapsedTimer = setTimeout(timeActivity, 1000);
}
