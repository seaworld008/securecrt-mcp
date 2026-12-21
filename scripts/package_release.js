#!/usr/bin/env node
"use strict";
const fs = require("node:fs"),
  path = require("node:path"),
  crypto = require("node:crypto"),
  assert = require("node:assert/strict"),
  { zip } = require("./zip"),
  { windowsUserFiles } = require("./windows_bundle");
const root = path.resolve(__dirname, "..");
const version = () =>
  fs
    .readFileSync(path.join(root, "Cargo.toml"), "utf8")
    .match(/^version\s*=\s*"([^"]+)"/m)[1];

// An allowlist keeps private evidence, test fixtures, old releases and build
// scripts out of user downloads, even when present in a developer checkout.
const guides = [
  "LICENSE", "AGENTS.md", "README.md", "README.en.md",
  "START-HERE.md", "START-HERE.en.md",
  "vendor/portable-pty/LICENSE.md", "vendor/portable-pty/UPSTREAM.md",
  "docs/agent-setup.md", "docs/agent-maintenance.md", "docs/security-model.md",
  "docs/clients/command-line.md", "docs/connectors.md", "docs/persistent-terminal.md",
  "docs/troubleshooting.md", "docs/support-matrix.md", "docs/support-policy.md",
  "clients/SecureCRT.Session.ps1", "clients/SecureCRT.ps1", "clients/persistent_client.js",
  "clients/script_transport.js", "clients/securecrt_client.js",
  ...["README", "installation", "operations", "agent-usage", "clients/codex", "clients/claude"]
    .flatMap(n => ["docs/" + n + ".md", "docs/" + n + ".en.md"]),
];

function member(name, local, tag) {
  const file = path.join(root, name);
  const stat = fs.lstatSync(file);
  assert(stat.isFile(), "expected regular bundle member " + name);
  let data = fs.readFileSync(file);
  if (name.endsWith(".md")) {
    // Keep install, operations and recovery usable offline. References to
    // source-only material must open the matching tag, never a moving main.
    const content = data.toString("utf8").replace(/\]\(([^)\s]+)\)/g, (match, href) => {
      if (href.startsWith("#") || /^[a-z]+:/i.test(href)) return match;
      const [link, fragment] = href.split("#");
      const rel = path.posix.normalize(path.posix.join(path.posix.dirname(name), link));
      if (local.has(rel)) return match;
      assert(!rel.startsWith("../") && fs.existsSync(path.join(root, rel)),
        "invalid source reference in " + name + ": " + href);
      return "](https://github.com/seaworld008/securecrt-mcp/blob/" + tag + "/" +
        rel.split("/").map(encodeURIComponent).join("/") + (fragment ? "#" + fragment : "") + ")";
    });
    data = Buffer.from(content);
  }
  return {name, data, mode: 0o100644};
}

function manifest(binary, target) {
  const v = version();
  const windows = target.toLowerCase().includes("windows");
  const mac = target.includes("darwin") || (target === "validation-native" && process.platform === "darwin");
  const files = [...guides, "docs/releases/" + v + ".md"];
  if (mac) files.push("bridge/mcp-securecrt.py");
  const local = new Set(files);
  const installers = windows
    ? windowsUserFiles(v)
    : [
        {
          name: mac ? "install.command" : "install.sh",
          data: Buffer.from(
            '#!/bin/sh\nset -eu\ncd -- "$(dirname -- "$0")"\nexec ./securecrt-mcp install\n',
          ),
          mode: 0o100755,
        },
      ];
  const entries = [
    ...installers,
    {
      name: path.basename(binary),
      data: fs.readFileSync(binary),
      mode: 0o100755,
    },
    ...files.map(name => member(name, local, "v" + v)),
  ];
  assert.equal(
    new Set(entries.map((e) => e.name)).size,
    entries.length,
    "duplicate manifest member",
  );
  return entries;
}
function run(binary, target) {
  binary = path.resolve(binary);
  assert(fs.statSync(binary).isFile());
  assert(/^[a-zA-Z0-9_-]+$/.test(target), "invalid target");
  const dest = path.join(root, "dist");
  fs.mkdirSync(dest, { recursive: true });
  const archive = path.join(
      dest,
      "securecrt-mcp-" + version() + "-" + target + ".zip",
    ),
    data = zip(manifest(binary, target));
  fs.writeFileSync(archive, data);
  const checksum = crypto.createHash("sha256").update(data).digest("hex");
  fs.writeFileSync(
    archive + ".sha256",
    checksum + "  " + path.basename(archive) + "\n",
  );
  console.log(path.basename(archive) + " " + checksum);
  return archive;
}
if (require.main === module)
  try {
    run(process.argv[2], process.argv[3]);
  } catch (e) {
    console.error(e.message);
    process.exitCode = 1;
  }
module.exports = { run, manifest, version, root };
