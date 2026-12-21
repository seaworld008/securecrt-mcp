#!/usr/bin/env node
"use strict";
const fs = require("node:fs");
const path = require("node:path");
const { MCP, fixture, assert, readJSON, writeJSON, hash } = require("./node_harness");
const { FileAdapter } = require("./file_transport_fault_smoke");

async function run(binary, evidence) {
  const results = { binary_sha256: hash(binary), tests: {} };
  const f = await fixture(binary, { persistent: true });
  let m, other;
  const windows = [];
  async function check(label, test) {
    try {
      await test();
      results.tests[label] = "PASS";
    } catch (e) {
      results.tests[label] = "FAIL";
      console.error("FAIL:", label, "at test line", e.stack.match(/operations_regression\.js:(\d+)/)?.[1]);
    }
  }
  try {
    m = await new MCP(binary, f.env).start();
    const list = await m.tool("connector_list");
    const target = list.securecrt[0].target;
    const open = { backend: "securecrt", mode: "exec", target };
    const { session_id } = await m.tool("connector_open", open);
    const request = { session_id, mode: "posix", command: "printf isolated", operation_id: "bounded" };
    await check("effective timeout 33400 versus 30000, zero sends", async () => {
      const response = await m.tool("connector_exec", { ...request, timeout_ms: 33400 }, true);
      const d = response.error.data;
      assert.equal(d.error_code, "parameter_out_of_range");
      assert.equal(d.field, "timeout_ms");
      assert.equal(d.requested, 33400);
      assert.equal(d.maximum, 30000);
      assert.equal(d.unit, "ms");
      assert.equal(d.sent, false);
      assert.equal(d.operation_id, "bounded");
      assert.equal(f.bridge.sent.length, 0);
    });
    await check("a fabricated prefix cannot recover a suffix from the cache", async () => {
      const off = session_id.replace("securecrt/", "securecrt/different-instance/");
      const result = await m.tool("connector_read_screen", { session_id: off }, true);
      assert.equal(result.error.data.error_code, "stale_attachment");
    });
    const original = f.bridge.method.bind(f.bridge);
    await check("mismatched binding reply is refused", async () => {
      f.bridge.method = async (name, params) => {
        const value = await original(name, params);
        if (name === "attach") value.session = list.securecrt[1].target;
        return value;
      };
      try {
        const result = await m.tool("connector_open", open, true);
        assert.equal(result.error.data.sent, false);
      } finally { f.bridge.method = original; }
    });
    const receipt = await m.tool("connector_exec", { ...request, operation_id: "scope" });
    assert.equal(receipt.state, "completed");
    other = await new MCP(binary, f.env).start();
    await check("a fresh Engine cannot claim an old receipt or attachment", async () => {
      const missing = await other.tool("connector_get_status", { operation_id: "scope" }, true);
      assert.equal(missing.error.data.sent, null);
      const stale = await other.tool("connector_heartbeat", { session_id }, true);
      assert.equal(stale.error.data.error_code, "stale_attachment");
      const found = await m.tool("connector_get_status", { operation_id: "scope" });
      assert.equal(found.command_id, receipt.command_id);
      assert.equal(f.bridge.sent.length, 1);
    });
    await other.close();
    other = null;
    await check("detached repeat retrieves only the original local receipt",async()=>{
      await m.tool("connector_close",{session_id});
      const repeat=await m.tool("connector_exec",{...request,operation_id:"scope",max_bytes:4});
      assert.equal(repeat.command_id,receipt.command_id);
      assert.equal(repeat.text,receipt.text.slice(0,4));
      const conflict=await m.tool("connector_exec",{...request,operation_id:"scope",command:"printf changed"},true);
      assert.equal(conflict.error.data.error_code,"operation_conflict");
      assert.equal(f.bridge.sent.length,1);
    });
    const file = path.join(f.home, "bridge.json");
    const secret = readJSON(file);
    secret.ipc_dir = path.join(f.home, "isolated-ipc");
    writeJSON(file, secret);
    for (const id of ["00000000-0000-4000-8000-000000000001", "ffffffff-ffff-4fff-8fff-ffffffffffff"]) {
      windows.push(new FileAdapter(secret.ipc_dir, secret.token, id));
    }
    const [old, fresh] = windows;
    const stub = old.fake.method.bind(old.fake);
    old.fake.method = async (name, p) => {
      const result = await stub(name, p);
      if (name === "ping") {
        result.capabilities = [];
        result.bridge_version = "0.5.7";
      }
      return result;
    };
    other = await new MCP(binary, f.env).start();
    await check("old first instance cannot disable binding on a healthy peer", async () => {
      const bound = await other.tool("connector_open", { ...open, target: fresh.instance + "/session/1" });
      assert(bound.session_id);
      assert.equal(old.calls.length, 0);
      assert.equal((await other.tool("connector_exec", { ...request, session_id: bound.session_id })).state, "completed");
      assert.equal(fresh.fake.sent.length, 1);
      assert.equal(old.fake.sent.length, 0);
    });
    await check("per-instance doctor reports version skew without raw endpoints", async () => {
      const doctor = await other.tool("connector_doctor");
      assert.equal(doctor.limits.max_command_timeout_ms, 30000);
      const reports = doctor.backends.securecrt.instances;
      assert.equal(reports.length, 2);
      assert(reports.some(x => x.loaded_version === "0.5.7" && x.version_match === false));
      const json = JSON.stringify(doctor);
      for (const secretValue of [f.home, secret.token, old.instance, fresh.instance, session_id])
        assert(!json.includes(secretValue));
    });
  } finally {
    if (other) await other.close();
    if (m) await m.close();
    for (const w of windows) w.close();
    await f.close();
    if (evidence) fs.writeFileSync(evidence, JSON.stringify(results, null, 2) + "\n", { flag: "wx" });
  }
  assert(!Object.values(results.tests).includes("FAIL"), "operational regressions");
  console.log("PASS: isolated schema/expiry, binding identity, instance negotiation and redacted doctor");
}
if (require.main === module) run(process.argv[2], process.argv[3]).catch((e) => {
  console.error(e);
  process.exitCode = 1;
});
module.exports = { run };
