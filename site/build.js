"use strict";
// Static, bilingual GitHub Pages. No remote asset, service or browser SDK.
const fs = require("node:fs");
const path = require("node:path");
const assert = require("node:assert/strict");
const { root, version } = require("../scripts/package_release");
const { zh, en } = require("./content");
const { terminal } = require("./terminal");

const repo = "https://github.com/seaworld008/securecrt-mcp";
const url = "https://seaworld008.github.io/securecrt-mcp/";
const release = "v" + version();
const files = {
  windows:"x86_64-pc-windows-msvc",arm:"aarch64-apple-darwin",
  intel:"x86_64-apple-darwin",linux:"x86_64-unknown-linux-gnu",
};
const archive = id => "securecrt-mcp-" + version() + "-" + files[id] + ".zip";
const assets = repo + "/releases/download/" + release + "/";
const blob = repo + "/blob/" + release + "/";
const escape = text => text.replaceAll("&","&amp;").replaceAll("<","&lt;").replaceAll(">","&gt;").replaceAll('"',"&quot;");
const icons = {
  more:'<path d="M5 12h14m-6-6 6 6-6 6"/>',
  link:'<path d="M5 19 19 5M6 5h13v13"/>',
  download:'<path d="M12 3v12m-5-5 5 5 5-5M4 15v5h16v-5"/>',
  play:'<circle cx="12" cy="12" r="9"/><path d="m10 8 6 4-6 4Z" stroke-width="1.2" fill="currentColor"/>',
  globe:'<circle cx="12" cy="12" r="9"/><ellipse cx="12" cy="12" rx="4" ry="9"/><path d="M3 12h18"/>',
  github:'<path stroke="none" fill="currentColor" d="M12 1C5.8 1 1 5.88 1 12c0 4.86 3.16 9 7.52 10.45.55.1.76-.25.76-.54v-2.1c-3.06.66-3.7-1.3-3.7-1.3-.5-1.27-1.24-1.61-1.24-1.61-1.01-.7.07-.69.07-.69 1.11.08 1.7 1.14 1.7 1.14.98 1.7 2.6 1.22 3.23.94.1-.7.38-1.2.7-1.48-2.45-.28-5.03-1.23-5.03-5.45 0-1.2.43-2.2 1.14-2.96-.1-.27-.48-1.4.1-2.9 0 0 .92-.3 3.02 1.13a10.58 10.58 0 0 1 5.5 0c2.1-1.43 3.02-1.13 3.02-1.13.58 1.5.2 2.63.1 2.9.71.77 1.14 1.76 1.14 2.96 0 4.23-2.58 5.16-5.04 5.44.4.34.75 1.02.75 2.06v3.05c0 .3.2.65.77.54A11 11 0 0 0 23 12C23 5.88 18.2 1 12 1Z"/>',
  tabs:'<rect x="2" y="6" width="17" height="15" rx="2"/><path d="M6 3h14q2 0 2 2v11M6 11l3 3-3 3m5 0h4"/>',
  target:'<path d="M12 2.2 20.5 6v5c0 5.8-4.9 9.3-8.5 10.8C8.4 20.3 3.5 16.8 3.5 11V6Z"/><path d="m8.5 12 2.4 2.5 4.8-5"/>',
  receipt:'<path d="M12 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h12q2 0 2 2v4M7 8h7m-7 4h3m-3 4h1"/><circle cx="16.5" cy="15.5" r="4.5"/><path d="m20 19 2.5 2.5"/>',
  copy:'<rect x="8" y="8" width="13" height="13" rx="2"/><path d="M16 5V4q0-1-2-1H5q-2 0-2 2v9q0 2 2 2"/>',
  check:'<path d="m5 12 5 5 10-11"/>',
  terminal:'<path d="m5 6 6 6-6 6m7 0h7"/>',
  window:'<rect x="2" y="4" width="20" height="14" rx="2"/><path d="M8 21h8m-4-3v3"/>',
  up:'<path d="M12 20V4m-7 7 7-7 7 7"/>',
  plus:'<path d="M5 12h14m-7-7v14"/>',
};
const mark = '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 40 40"><rect width="40" height="40" rx="10" fill="#006342"/><g stroke="#f8ffe8" stroke-width="3.5" stroke-linejoin="round" fill="none"><path d="m9 12 8 8-8 8M20 28h11"/></g><path d="M24 10h6v6h-6z" fill="#6df4ac"/></svg>';
function icon(id) {
  assert(icons[id]);
  return '<svg class="icon" aria-hidden="true" width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.85" stroke-linejoin="round" stroke-linecap="round">' + icons[id] + '</svg>';
}
function prompt(lang) {
  const file = path.join(root, lang === en ? "README.en.md" : "README.md");
  const block = fs.readFileSync(file,"utf8").replace(/\r/g,"").match(/^```text\n([\s\S]*?)^```/m);
  assert(block && block[1].trim().split("\n").length === 8, "missing setup prompt");
  return escape(block[1].trim());
}
function switches(group,label,items,body) {
  const id = i => group + "-" + i;
  return `<div class="switch" data-switch>
    <div class="choices" data-label="${label}">${items.map((item,i) =>
      `<a href="#${id(i)}" id="select-${id(i)}">${item.tab || item.title}</a>`).join("")}</div>
    ${items.map((item,i) => `<div class="view" id="${id(i)}">${body(item,i)}</div>`).join("")}
  </div>`;
}

function page(t) {
  const english=t===en, base=english?"../":"./", suffix=english?".en":"";
  const doc = name => blob + "docs/" + name + suffix + ".md";
  const brand = `<a class="brand" href="#top"><img width="37" height="37" alt="" src="${base}mark.svg">SecureCRT MCP</a>`;
  const link=(href,name) => `<a class="inline" href="${href}">${name}${icon("link")}</a>`;
  const scenario = s => `<div class="scenario">
    <div class="task"><p class="request">${s.prompt}</p>
      <ol>${s.steps.map(([method,label])=>`<li><code>${method}</code><span>${label}</span></li>`).join("")}</ol>
    </div>
    <div class="console ${s.kind}">
      <div class="bar">${icon("terminal")} SecureCRT MCP <span>DEMO</span></div>
      <div class="output"><div class="result">${s.kind==="ok"?icon("check"):"!"} ${s.label}</div><samp>${s.output.map(escape).join("\n")}</samp></div>
      <p>${s.result}</p>
    </div>
  </div>`;
  const osPanel = o => `<div class="platform">
    <div><h3>${o.heading}</h3>
      <div class="artifacts">${o.targets.map(([id,label])=>`<a class="button primary" href="${assets+archive(id)}">${icon("download")}${t.zip} ${label}</a>`).join("")}</div>
      <div class="meta-links">${link(assets+"SHA256SUMS",t.sums)}${link(repo+"/releases",t.all)}</div>
    </div>
    <ol>${o.steps.map(step=>`<li>${step}</li>`).join("")}</ol>
  </div>`;
  return `<!doctype html>
<html lang="${t.lang}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta name="theme-color" content="#f8f8f2">
<meta name="description" content="${escape(t.description)}">
<meta name="referrer" content="no-referrer">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; base-uri 'none'; form-action 'none'; img-src 'self'; style-src 'self'; script-src 'self'">
<title>${escape(t.title)}</title>
<link rel="canonical" href="${url+(english?"en/":"")}">
<link rel="alternate" hreflang="zh-CN" href="${url}">
<link rel="alternate" hreflang="en" href="${url}en/">
<link rel="alternate" hreflang="x-default" href="${url}">
<meta property="og:title" content="${escape(t.title)}">
<meta property="og:locale" content="${t.locale}">
<meta property="og:type" content="website">
<meta property="og:url" content="${url+(english?"en/":"")}">
<meta property="og:description" content="${escape(t.description)}">
<meta property="og:image" content="${url}share.png">
<meta property="og:image:width" content="1200">
<meta property="og:image:height" content="630">
<meta property="og:image:alt" content="${t.alt}">
<meta name="twitter:card" content="summary_large_image">
<link rel="icon" href="${base}mark.svg" type="image/svg+xml">
<link rel="stylesheet" href="${base}style.css">
<script src="${base}interactions.js" defer></script>
</head>
<body id="top">
<a href="#main" class="skip">${t.skip}</a>
<header><div class="wrap mainbar">
  ${brand}
  <nav aria-label="${t.navLabel}">
    ${["#features","#demo","#download",doc("README")].map((target,i)=>`<a href="${target}">${t.nav[i]}${i===3?icon("link"):""}</a>`).join("")}
  </nav>
  <div class="actions"><a class="locale" href="${english?"../":"./en/"}" lang="${english?"zh-CN":"en"}" hreflang="${english?"zh-CN":"en"}">${icon("globe")}${t.alternate}</a>
    <a class="source" href="${repo}" aria-label="GitHub">${icon("github")}<span>GitHub</span></a>
  </div>
</div></header>
<main id="main">
  <section class="hero wrap" aria-labelledby="headline">
    <div class="pitch">
      <a class="release" href="${repo}/releases/tag/${release}"><b>${release}</b>${t.release} ${icon("more")}</a>
      <h1 id="headline">${t.hero[0]}<br><span>${t.hero[1]}</span><i aria-hidden="true"></i></h1>
      <p>${t.intro}</p>
      <div class="buttons"><a class="button primary" href="#download">${icon("download")}${t.download}</a>
        <a class="button secondary" href="#demo">${icon("play")}${t.try}</a>
      </div>
      <div class="platform-note">${icon("window")} Windows <em>·</em> macOS <em>·</em> Linux <span>${t.license}</span></div>
    </div>
    <div class="illustration"><img fetchpriority="high" width="684" height="548" src="${base}terminal.svg" alt="${t.alt}"></div>
  </section>
  <section class="features wrap" aria-label="${t.featureHeading}" id="features">
    ${t.features.map(([id,title,caption])=>`<article><div class="symbol">${icon(id)}</div><div><h2>${title}</h2><p>${caption}</p></div></article>`).join("")}
  </section>
  <section id="demo" class="demo block"><div class="wrap">
    <h2>${t.demo}</h2><p class="lead">${t.demoIntro}</p>
    ${switches("scenario",t.scenario,t.scenarios,scenario)}
    <div class="more"><span>${t.sandbox}</span><div>${link(doc("operations"),t.demoLink)}${link(blob+"docs/connectors.md#tool-directory",t.tools)}</div></div>
  </div></section>
  <section id="download" class="wrap block"><h2>${t.install}</h2><p class="lead">${t.installIntro}</p>
    ${switches("platform",t.system,t.packages,osPanel)}
    <div class="guide">${link(doc("installation"),t.guide)}${link(doc("clients/codex"),"Codex")}${link(doc("clients/claude"),"Claude")}</div>
    <aside><div class="agent">
      <div><h3>${t.agent}</h3><p>${t.agentBody}</p></div>
      <button class="button secondary" data-copy data-ok="${t.copied}" data-fail="${t.denied}" hidden>${icon("copy")}<span>${t.copy}</span></button>
    </div><details id="prompt"><summary>${t.preview}</summary><pre tabindex="0">${prompt(t)}</pre></details>
    <div role="status" aria-live="polite" id="copied"></div></aside>
  </section>
  <section class="wrap faq block" id="faq"><h2>${t.faq}</h2><div>
    ${t.questions.map(([q,a])=>`<details><summary>${q}${icon("plus")}</summary><p>${a}</p></details>`).join("")}
  </div></section>
</main>
<footer><div class="wrap"><div>${brand}<p>${t.project}</p></div>
  <div class="endlinks"><a href="${repo}">${t.source}</a><a href="${blob}SECURITY.md">${t.security}</a><a href="${blob}docs/acceptance/operations-2026-12-21.md">${t.evidence}</a><a href="#top">${t.top} ${icon("up")}</a></div>
</div></footer>
</body></html>
`;
}

function build() {
  const out = path.join(root, "dist/pages");
  const pages = {
    "index.html":page(zh), "en/index.html":page(en), "terminal.svg":terminal(), "mark.svg":mark,
    "robots.txt":"User-agent: *\nAllow: /\nSitemap: " + url + "sitemap.xml\n",
    "sitemap.xml":`<?xml version="1.0" encoding="UTF-8"?><urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9"><url><loc>${url}</loc></url><url><loc>${url}en/</loc></url></urlset>`,
  };
  for (const name of ["style.css","interactions.js"]) pages[name] = fs.readFileSync(path.join(__dirname,name),"utf8");
  pages["share.png"] = fs.readFileSync(path.join(__dirname,"share.png"));
  fs.mkdirSync(path.join(out,"en"), {recursive:true});
  for (const [name,data] of Object.entries(pages)) fs.writeFileSync(path.join(out,name),data);
  console.log("Built " + release + " static pages, " + Object.keys(pages).length + " files");
  return {out, pages};
}
if(require.main===module) build();
module.exports={build,archive,files,release,assets,repo};
