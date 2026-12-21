#!/usr/bin/env node
"use strict";
const fs = require("node:fs"),
  path = require("node:path"),
  { MCP, fixture, assert } = require("./node_harness");
async function run(binary) {
  const f = await fixture(binary);
  let m;
  try {
    const cfg = path.join(f.home, "config.toml");
    fs.writeFileSync(
      cfg,
      fs.readFileSync(cfg, "utf8").replace("max_jobs = 32", "max_jobs = 4"),
    );
    m = await new MCP(binary, f.env).start();
    const target = (await m.tool("connector_list")).securecrt[0].id,
      sid = (
        await m.tool("connector_open", {
          backend: "securecrt",
          target,
          mode: "exec",
        })
      ).session_id;
    const exec = (extra) =>
      m.tool("connector_exec", {
        session_id: sid,
        command: "printf hello",
        mode: "posix",
        wait_ms: 10000,
        ...extra,
      });
    const original = await exec({ operation_id: "original" });
    for (let i = 0; i < 12; i++)
      assert.equal(
        (await exec({ operation_id: "cache-" + i })).state,
        "completed",
      );
    const before = f.bridge.sent.length,
      old = await m.tool(
        "connector_exec",
        {
          session_id: sid,
          command: "printf hello",
          mode: "posix",
          operation_id: "original",
        },
        true,
      );
    assert.equal(old.error.data.error_code, "command_not_found");
    assert.equal(old.error.data.sent, null);
    for (const [tool, args, code] of [
      ["connector_get_status", { command_id: original.command_id }, "command_not_found"],
      ["connector_read", { command_id: original.command_id }, "command_not_found"],
      ["connector_get_status", { operation_id: "original" }, "operation_not_found"],
      ["connector_get_batch_status", { batch_id: "securecrt/no-record" }, "batch_not_found"],
    ]) {
      const missing = (await m.tool(tool, args, true)).error.data;
      assert.equal(missing.error_code, code);
      assert.equal(missing.state, "unknown");
      assert.equal(missing.sent, null);
      assert.equal(missing.automatic_retry, false);
    }
    assert.equal(f.bridge.sent.length, before, "eviction replayed");
    // A completion marker alone does not authorize a new command if the
    // adapter's cleanup response is missing positive release evidence.
    const peer=(await m.tool("connector_open",{backend:"securecrt",mode:"exec",
      target:(await m.tool("connector_list")).securecrt[1].target})).session_id;
    const originalMethod=f.bridge.method.bind(f.bridge);
    f.bridge.method=async (name, params) => {
      const value=await originalMethod(name, params);
      if(name==="end") delete value.released;
      return value;
    };
    const incomplete=await exec({session_id:peer,operation_id:"missing-release"});
    assert.equal(incomplete.exit_code,0);
    assert.equal(incomplete.error_code,"cleanup_unverified");
    assert.equal(incomplete.requires_idle_ack,true);
    const blocked=await m.tool("connector_exec",{session_id:peer,command:"printf blocked"},true);
    assert.equal(blocked.error.data.sent,false);
    assert.equal(f.bridge.sent.length,before+1);
    f.bridge.method=originalMethod;
    f.bridge.fault = "no-send-evidence";
    const unknown = await exec({});
    assert.equal(unknown.state, "unknown");
    assert.equal(unknown.sent, null);
    await m.close();
    m = null;
    f.bridge.active.clear(); // Explicit fixture reset; never a production recovery.
    m = await new MCP(binary, f.env).start();
    const fresh = (
      await m.tool("connector_open", {
        backend: "securecrt",
        target,
        mode: "exec",
      })
    ).session_id;
    const grace = await m.tool("connector_exec", {
      session_id: fresh,
      command: "grace-command",
      mode: "posix",
      wait_ms: 0,
    });
    assert.equal(grace.state, "running");
    await m.close();
    m = null;
    assert.equal(
      f.bridge.active.size,
      0,
      "graceful EOF abandoned almost complete capture",
    );
    assert.equal(f.bridge.interrupts.length, 0);
    console.log(
      "PASS: cache eviction no replay, malformed send evidence retained unknown, bounded graceful EOF drain, shutdown no implicit interrupt",
    );
  } finally {
    if (m) await m.close();
    await f.close();
  }
}
if (require.main === module)
  run(process.argv[2]).catch((e) => {
    console.error(e);
    process.exitCode = 1;
  });
module.exports = { run };
