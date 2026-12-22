// Turning a twyn's reply into the page: a small, safe subset of Markdown (everything is
// escaped first, so a reply can never add its own HTML), with the steps that really ran
// (lines starting "› ", "✓ ", "✗ ", "! ") shown as a quiet trail.
"use strict";

function escapeHtml(s) {
  return s.replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
}

/** Inline marks on already-escaped text: code, bold, italics and web links. */
function inline(s, native=false, depth=0) {
  if(depth>3)return s;
  // Only scan escaped input. Never run another replacement on generated tags.
  const token=/`([^`\n]+)`|\[([^\]\n]+)\]\((https?:\/\/[^\s)]+)\)|(https?:\/\/[^\s<)]+[^\s<).,;:!?])|(\*\*|__)([^\n]+?)\5|(^|[\s(])([*_])([^\s*_][^*_\n]*?)\8(?=$|[\s.,;:!?)])/g;
  return s.replace(token,(_,code,title,url,plain,bold,strong,prefix,em,italic)=>{
    if(code)return native?`<tt>${code}</tt>`:`<code>${code}</code>`;
    if(url||plain)return native?`<span foreground="#9fe0ff">${title||plain}</span>${title?` (${url})`:""}`:
      `<a data-href="${url||plain}">${title||plain}</a>`;
    if(bold)return `<b>${inline(strong,native,depth+1)}</b>`;
    return `${prefix}<i>${inline(italic,native,depth+1)}</i>`;
  });
}

const TRAIL = [["› ", "run"], ["✓ ", "ok"], ["✗ ", "no"], ["! ", "warn"]];

/** Emoji characters, as the core filters them (see is_emoji in src/local.rs). */
const EMOJI = /[\u{1F000}-\u{1FAFF}\u{2600}-\u{26FF}\u{2705}\u{2728}\u{274C}\u{274E}\u{2753}-\u{2755}\u{2757}\u{2763}\u{2764}\u{2795}-\u{2797}\u{27B0}\u{27BF}\u{2B50}\u{2B55}\u{2B1B}\u{2B1C}\u{200D}\u{FE0F}]/gu;

/** List items as HTML, each deeper one inside the item above it. */
function nestList(items, fmt) {
  const open = [];
  let html = "";
  const close = () => { html += `</li></${open.pop().tag}>`; };
  for (const {tag,n,depth,value} of items) {
    while (open.length && (depth<open.at(-1).depth || depth===open.at(-1).depth && tag!==open.at(-1).tag)) close();
    if (depth===open.at(-1)?.depth) html += "</li>";
    else { open.push({tag,depth}); html += `<${tag}>`; }
    html += `<li${n?` value="${parseInt(n,10)}"`:""}>${fmt(value)}`;
  }
  while (open.length) close();
  return html;
}

/** The cells of an escaped table row. */
const cells = (line) => line.trim().replace(/\\\|/g,"&#124;").replace(/^\||\|$/g,"").split("|").map((s) => s.trim());

function renderReply(text,native=false) {
  const out = [];
  let para = [], table = null, list = null, fence = null;
  const fmt = s=>inline(s,native);
  const flushPara = () => {
    if (para.length) out.push(native?para.map(fmt).join("\n"):`<p>${para.map(fmt).join("<br>")}</p>`);
    para=[];
    if (table) {
      const rows=table.map(row=>table[0].map((_,i)=>fmt(row[i]||"")));
      out.push(native?rows.map((row,i)=>row.map(c=>i?c:`<b>${c}</b>`).join("  ·  ")).join("\n"):
        `<table>${rows.map((row,i)=>`<tr>${row.map(c=>i?`<td>${c}</td>`:`<th>${c}</th>`).join("")}</tr>`).join("")}</table>`);
    }
    table=null;
  };
  const flushList = () => {
    if(!list)return;
    out.push(native?list.map(({n,depth,value})=>`${"  ".repeat(depth)}<span foreground="#9fe0ff">${n||"•"}</span>  ${fmt(value)}`).join("\n"):
      nestList(list,fmt));
    list=null;
  };
  const flushFence=()=>{
    const code=fence.lines.join("\n");
    out.push(native?`<tt>${code}</tt>`:`<pre><code>${code}</code></pre>`);
    fence=null;
  };
  for (const raw of text.replace(/\r\n?/g,"\n").split("\n")) {
    if (fence !== null) {
      if (raw.trim()===fence.marker) flushFence();
      else fence.lines.push(escapeHtml(raw));
      continue;
    }
    const marker=/^\s*(`{3,}|~{3,})/.exec(raw);
    if (marker) { flushPara(); flushList(); fence = {marker:marker[1],lines:[]}; continue; }
    const trail = TRAIL.find(([m]) => raw.trimStart().startsWith(m));
    if (trail) { flushPara(); flushList(); out.push(native?`<tt>${escapeHtml(raw)}</tt>`:`<div class="step ${trail[1]}">${escapeHtml(raw.trim())}</div>`); continue; }
    const line = escapeHtml(raw.split(/(`[^`]*`)/).map((s,i)=>i%2?s:s.replace(EMOJI,"")).join(""));
    if (!raw.trim()) { flushPara(); continue; }
    const heading = /^\s*(#{1,6})\s+(.+?)(?:\s+#+)?\s*$/.exec(line);
    const standalone=/^\s*(\*\*|__)(.{1,78}?)\1\s*$/.exec(line);
    if (heading||standalone) {
      flushPara(); flushList();
      const level=heading?Math.min(heading[1].length,3):3;
      const body=fmt((heading||standalone)[2]);
      out.push(native?`<span size="${level===1?"x-large":"large"}" weight="bold">${body}</span>`:`<h${level}>${body}</h${level}>`);continue;
    }
    if(/^\s*(?:-{3,}|\*{3,}|_{3,})\s*$/.test(line)){
      flushPara();flushList();if(!native)out.push("<hr>");continue;
    }
    if(/^\s*&gt; /.test(line)){
      flushPara();flushList();const quote=fmt(line.replace(/^\s*&gt; /,""));
      out.push(native?`<i>${quote}</i>`:`<blockquote>${quote}</blockquote>`);continue;
    }
    const bullet = /^\s*[-+*•]\s+(.*)/.exec(line);
    const numbered = /^\s*(\d{1,6})[.)]\s+(.*)/.exec(line);
    if (bullet || numbered) {
      flushPara();
      const depth = /^\s*/.exec(raw)[0].replace(/\t/g,"    ").length>>1;
      list = list || [];
      list.push({tag:bullet?"ul":"ol",n:numbered?numbered[1]+".":"",depth,value:bullet?bullet[1]:numbered[2]});
      continue;
    }
    flushList();
    if (table) {
      if (line.includes("|")) { table.push(cells(line)); continue; }
      flushPara();
    }
    // A row of dashes makes the line above it a table's heading.
    if (para.length && /^\s*\|?(\s*:?-+:?\s*\|)+(\s*:?-+:?\s*)?$/.test(line) && cells(line).length===cells(para.at(-1)).length) {
      const head=cells(para.pop());
      flushPara(); table=[head]; continue;
    }
    para.push(line);
  }
  if (fence !== null) flushFence();
  flushPara(); flushList();
  return out.join(native?"\n\n":"");
}

/** A site's name for the search animation, like "en.wikipedia.org". */
function hostOf(url) {
  try { return new URL(url).host.replace(/^www\./, ""); } catch { return url; }
}
