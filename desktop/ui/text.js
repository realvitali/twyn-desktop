// Turning a twyn's reply into the page: a small, safe subset of Markdown (everything is
// escaped first, so a reply can never add its own HTML), with the steps that really ran
// (lines starting "› ", "✓ ", "✗ ", "! ") shown as a quiet trail.
"use strict";

function escapeHtml(s) {
  return s.replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
}

/** Inline marks on already-escaped text: code, bold, italics and web links. */
function inline(s) {
  const codes = [];
  s = s.replace(/`([^`]+)`/g, (_, c) => { codes.push(c); return `\u0000${codes.length - 1}\u0000`; });
  s = s
    .replace(/\*\*([^*]+)\*\*/g, "<strong>$1</strong>")
    .replace(/(^|[\s(])\*([^*\s][^*]*)\*/g, "$1<em>$2</em>")
    .replace(/\[([^\]]+)\]\((https?:\/\/[^\s)]+)\)/g, '<a data-href="$2">$1</a>')
    .replace(/(^|[\s(])(https?:\/\/[^\s<)]+[^\s<).,;:!?])/g, '$1<a data-href="$2">$2</a>');
  return s.replace(/\u0000(\d+)\u0000/g, (_, i) => `<code>${codes[+i]}</code>`);
}

const TRAIL = [["› ", "run"], ["✓ ", "ok"], ["✗ ", "no"], ["! ", "warn"]];

function renderReply(text) {
  const out = [];
  let para = [], list = null, fence = null;
  const flushPara = () => { if (para.length) out.push(`<p>${inline(para.join("<br>"))}</p>`); para = []; };
  const flushList = () => { if (list) out.push(`<${list.tag}>${list.items.map((i) => `<li>${inline(i)}</li>`).join("")}</${list.tag}>`); list = null; };
  for (const raw of text.split("\n")) {
    const line = escapeHtml(raw);
    if (fence !== null) {
      if (/^\s*(```|~~~)/.test(raw)) { out.push(`<pre><code>${fence.join("\n")}</code></pre>`); fence = null; }
      else fence.push(line);
      continue;
    }
    if (/^\s*(```|~~~)/.test(raw)) { flushPara(); flushList(); fence = []; continue; }
    const trail = TRAIL.find(([m]) => raw.trimStart().startsWith(m));
    if (trail) { flushPara(); flushList(); out.push(`<div class="step ${trail[1]}">${line.trim()}</div>`); continue; }
    if (!raw.trim()) { flushPara(); flushList(); continue; }
    const heading = /^#{1,4}\s+(.*)/.exec(line);
    if (heading) { flushPara(); flushList(); out.push(`<h3>${inline(heading[1])}</h3>`); continue; }
    const bullet = /^\s*[-*•]\s+(.*)/.exec(line);
    const numbered = /^\s*\d+[.)]\s+(.*)/.exec(line);
    if (bullet || numbered) {
      flushPara();
      const tag = bullet ? "ul" : "ol";
      if (list && list.tag !== tag) flushList();
      list = list || { tag, items: [] };
      list.items.push((bullet || numbered)[1]);
      continue;
    }
    flushList();
    para.push(line);
  }
  if (fence !== null) out.push(`<pre><code>${fence.join("\n")}</code></pre>`);
  flushPara(); flushList();
  return out.join("");
}

/** A site's name for the search animation, like "en.wikipedia.org". */
function hostOf(url) {
  try { return new URL(url).host.replace(/^www\./, ""); } catch { return url; }
}
