#!/usr/bin/env node
"use strict";
// No browser or network dependency. The manual deployment also supplies the
// published release manifest to prevent promoting a draft or a missing asset.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const {build,archive,files,release,assets,repo} = require("../site/build");
const {root} = require("../scripts/package_release");

function checkPages(metadata) {
  const {out,pages} = build();
  const expected = new Set(["index.html","en/index.html","terminal.svg","mark.svg","robots.txt",
    "share.png","sitemap.xml","style.css","interactions.js"]);
  assert.deepEqual(new Set(Object.keys(pages)),expected);
  const written=new Set();
  for(const name of fs.readdirSync(out,{recursive:true})) {
    const stat=fs.lstatSync(path.join(out,name));
    if(stat.isDirectory() && name==="en")continue;
    assert(stat.isFile() && stat.nlink===1,"only regular, unlinked assets");
    written.add(name.split(path.sep).join("/"));
  }
  assert.deepEqual(written,expected,"remove unexpected output before publishing");
  assert(pages["share.png"].readUInt32BE(16)===1200 && pages["share.png"].readUInt32BE(20)===630);
  const downloads=Object.keys(files).map(archive).sort();
  const workflow=fs.readFileSync(path.join(root,".github/workflows/release.yml"),"utf8");
  for(const target of Object.values(files))assert(workflow.includes("target: "+target));
  const methods=Array.from(fs.readFileSync(path.join(root,"src/server.rs"),"utf8")
    .matchAll(/async fn (connector_[a-z_]+)\(/g), m=>m[1]);
  const guide=fs.readFileSync(path.join(root,"docs/connectors.md"),"utf8").split("## Tool directory")[1].split("\n## ")[0];
  assert.equal(methods.length,24);
  for (const method of methods) assert(guide.includes(method),method+" needs documentation");
  for (const [name,lang] of [["index.html","zh-CN"],["en/index.html","en"]]) {
    const html=pages[name], ids=Array.from(html.matchAll(/\sid="([^"]+)"/g),m=>m[1]);
    assert.equal(new Set(ids).size,ids.length);
    assert(html.includes('<html lang="'+lang+'">'));
    assert(html.includes("default-src 'none'") && !/<(?:iframe|form|script\s*>)/i.test(html));
    assert(!/\b(?:fetch|XMLHttpRequest|WebSocket|sendBeacon|localStorage|sessionStorage)\b/.test(pages["interactions.js"]));
    const matches=[];
    for (const [,attr,href] of html.matchAll(/\s(href|src)="([^"]+)"/g)) {
      if(href.startsWith("#"))assert(ids.includes(href.slice(1)),href);
      else if(href.startsWith("https:")) {
        assert.equal(attr,"href");
        assert(href===repo || href.startsWith(repo+"/") ||
          href.startsWith("https://seaworld008.github.io/securecrt-mcp/"));
        if(href.startsWith(assets) && href.endsWith(".zip"))matches.push(href.slice(assets.length));
        const prefix=repo+"/blob/"+release+"/";
        if(href.startsWith(prefix)) {
          const file=href.slice(prefix.length).split("#")[0];
          assert(!file.includes("..") && fs.statSync(path.join(root,file)).isFile(),file);
        }
      } else {
        const resolved=path.posix.join(path.posix.dirname(name),href,href.endsWith("/")?"index.html":"");
        assert(expected.has(resolved),href);
      }
    }
    assert.deepEqual(matches.sort(),downloads);
    assert(html.includes(assets+"SHA256SUMS"));
    assert.equal(html.match(/class="view"/g).length,6);
    assert.equal(html.match(/data-switch/g).length,2);
    assert(html.includes("connector_doctor") && html.includes("verification_expired"));
    assert.equal(html.match(/<pre[^>]*>([\s\S]+?)<\/pre>/)[1].split("\n").length,8);
  }
  if (metadata) {
    const actual=JSON.parse(fs.readFileSync(metadata,"utf8"));
    assert(actual.tag_name===release && actual.draft===false && actual.prerelease===false);
    for(const filename of [...downloads,"SHA256SUMS"]) {
      const matches=actual.assets.filter(a=>a.name===filename && a.state==="uploaded");
      assert.equal(matches.length,1,filename);
      assert.equal(matches[0].browser_download_url,assets+filename);
      assert(/^sha256:[a-f0-9]{64}$/.test(matches[0].digest));
    }
  }
  console.log("PASS: static Chinese and English site, 24 tools, no remote assets, four versioned ZIPs and checksums");
}
if(require.main===module)checkPages(process.argv[2]);
