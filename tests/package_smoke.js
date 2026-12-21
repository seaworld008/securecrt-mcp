#!/usr/bin/env node
"use strict";
const fs = require("node:fs"),
  path = require("node:path"),
  crypto = require("node:crypto"),
  { assert } = require("./node_harness"),
  { run: pack, manifest } = require("../scripts/package_release"),
  { unzip } = require("../scripts/zip");
function run(binary, target) {
  binary = path.resolve(binary);
  const archive = pack(binary, target),
    bytes = fs.readFileSync(archive),
    [checksum, filename] = fs
      .readFileSync(archive + ".sha256", "ascii")
      .trim()
      .split("  ");
  assert.equal(filename, path.basename(archive));
  assert.equal(
    checksum,
    crypto.createHash("sha256").update(bytes).digest("hex"),
  );
  // Verify executable permission bits used by Finder and Unix ZIP extractors.
  const permissions = new Map();
  let central = bytes.readUInt32LE(bytes.length - 6);
  while (bytes.readUInt32LE(central) === 0x02014b50) {
    const size = bytes.readUInt16LE(central + 28),
      extra = bytes.readUInt16LE(central + 30),
      comment = bytes.readUInt16LE(central + 32);
    const name = bytes
      .subarray(central + 46, central + 46 + size)
      .toString("utf8");
    permissions.set(name, bytes.readUInt32LE(central + 38) >>> 16);
    central += 46 + size + extra + comment;
  }
  assert(
    permissions.get(path.basename(binary)) & 0o111,
    "binary lost executable mode",
  );
  const windows = target.toLowerCase().includes("windows");
  const mac = target.includes("darwin") || (target === "validation-native" && process.platform === "darwin");
  if (!windows)
    assert(
      permissions.get(mac ? "install.command" : "install.sh") & 0o111,
      "platform installer lost executable mode",
    );
  const members = unzip(bytes),
    expected = manifest(binary, target);
  for (const guide of [
    "AGENTS.md",
    "START-HERE.md",
    "START-HERE.en.md",
    "docs/README.md",
    "docs/README.en.md",
    "docs/agent-setup.md",
    "docs/agent-maintenance.md",
    "docs/installation.en.md",
    "docs/agent-usage.en.md",
    "docs/operations.md",
    "docs/operations.en.md",
    "docs/clients/claude.en.md",
  ])
    assert(members.has(guide), "archive lacks Agent documentation: " + guide);
  assert.equal(members.size, expected.length);
  for (const old of ["securecrt-mcp-securecrt.js","securecrt-mcp-xshell.js","bridge/securecrt_bridge.py"]) {
    assert(!members.has(old),"retired script was republished");
  }
  assert.equal(mac, members.has("bridge/mcp-securecrt.py"));
  assert(members.has("LICENSE") && members.has("vendor/portable-pty/LICENSE.md"));
  assert(members.has("README.md") && members.has("README.en.md"));
  const names = [...members.keys()];
  assert(!names.some(n => /^(?:tests|scripts|site|support|docs\/(?:acceptance|superpowers|plans))\//.test(n)));
  assert(!names.some(n => /^mcp-(securecrt|xshell)\.js$/.test(n)), "duplicated embedded executables");
  assert(![...members.values()].some(b => b.includes("var MCP_BINARY_BASE64 = [\n") &&
    b.length > fs.statSync(binary).size), "unexpected embedded payload in user bundle");
  assert(names.filter(n => !n.includes("/")).length <= 8, "keep the download root focused");
  for (const e of expected)
    assert(
      members.get(e.name)?.equals(e.data),
      "archive bytes mismatch " + e.name,
    );
  assert(members.get(path.basename(binary)).equals(fs.readFileSync(binary)));
  assert(
    ![...members.keys()].some(
      (n) => n.endsWith(".py") && n !== "bridge/mcp-securecrt.py",
    ),
    "non-native Python leaked into bundle",
  );
  if (windows) {
    assert(members.has("Start.cmd"));
    const menu = members.get("Start.cmd").toString("utf8");
    for (const name of ["install.cmd", "initialize-only.cmd", "show-paths.cmd", "check-securecrt.cmd", "check-xshell.cmd",
      "terminal-status.cmd", "check-update.cmd", "update.cmd", "install-and-start-xshell.cmd",
      "install-and-start-securecrt.cmd", "start-securecrt.cmd", "start-xshell.cmd",
      "stop-securecrt.cmd", "stop-xshell.cmd", "export-portable.cmd"])
      assert(members.has("tools/" + name), "missing Windows user entry: " + name);
    assert.equal(names.filter(n=>n.endsWith(".cmd") && !n.includes("/")).length, 1);
    const calls = [...menu.matchAll(/^"%~dp0tools\\([\w-]+\.cmd)"\r?$/gm)];
    assert.equal(calls.length, 8);
    for (const [, name] of calls) assert(members.has("tools/" + name));
  }
  if (target.toLowerCase().includes("windows"))
    assert(
      ![...members.keys()].some((n) => n.endsWith(".py")),
      "Windows bundle contains Python",
    );
  for (const [name, data] of members)
    if (name.endsWith(".md"))
      for (const m of data
        .toString("utf8")
        .matchAll(/\]\(([^)\s]+)\)/g)) {
        const link = m[1].split("#")[0];
        if (link && !link.includes("://") && !link.startsWith("mailto:")) {
          const dest = path.posix.normalize(
            path.posix.join(path.posix.dirname(name), link),
          );
          assert(
            members.has(dest),
            "archive link missing: " + name + " -> " + link,
          );
        }
      }
  console.log(
    "PASS: exact manifest/bytes/CRC/SHA256, no tool Python, platform adapter boundary, archive links",
  );
  return archive;
}
if (require.main === module)
  try {
    run(process.argv[2], process.argv[3] || "validation-native");
  } catch (e) {
    console.error(e);
    process.exitCode = 1;
  }
module.exports = { run };
