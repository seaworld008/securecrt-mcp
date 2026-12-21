#!/usr/bin/env node
"use strict";
const fs = require("node:fs"),
  path = require("node:path"),
  {
    MCP,
    fixture,
    assert,
    command,
    readJSON,
    writeJSON,
    sleep,
  } = require("./node_harness");
async function run(binary) {
  const f = await fixture(binary),
    { bridge, env, home } = f;
  let mcp;
  try {
    const config = path.join(home, "config.toml"),
      saved = fs.readFileSync(config, "utf8"),
      token = readJSON(path.join(home, "bridge.json")).token;
    assert.equal((await command(binary, ["upgrade"], env)).code, 0);
    assert.equal(
      fs.readFileSync(config, "utf8"),
      saved,
      "upgrade reset policy",
    );
    assert.equal(
      readJSON(path.join(home, "bridge.json")).token,
      token,
      "upgrade rotated token",
    );
    assert(
      (await command(binary, ["doctor", "--offline"], env)).stdout.includes(
        "offline_checks=OK",
      ),
    );
    // Windows upgrade intentionally refreshes native IPC. Restore the isolated
    // developer TCP fixture after testing token/config preservation.
    const testSecret = readJSON(path.join(home, "bridge.json"));
    testSecret.ipc_dir = null;
    writeJSON(path.join(home, "bridge.json"), testSecret);
    const codex = (
      await command(
        binary,
        ["codex-config", "--approval-mode", "prompt", "--toolset", "terminal"],
        env,
      )
    ).stdout;
    assert(
      codex.includes('default_tools_approval_mode = "prompt"') &&
        !codex.includes("[mcp_servers.securecrt.tools.") &&
        !codex.includes('approval_mode = "approve"') &&
        codex.includes("connector_list") &&
        !codex.includes("securecrt_connector_list"),
    );
    fs.writeFileSync(
      config,
      saved.replace("max_output_bytes = 1048576", "max_output_bytes = 4096"),
    );
    mcp = await new MCP(binary, env).start();
    const tools = (await mcp.request("tools/list")).result.tools,
      names = Object.fromEntries(tools.map((t) => [t.name, t]));
    assert.equal(tools.length, 24);
    for (const name of ["connector_verify_target","connector_exec_multi","connector_exec_script","connector_upload","connector_download"]) {
      assert(names[name].annotations.destructiveHint && !names[name].annotations.readOnlyHint, name);
    }
    assert(names.connector_doctor.annotations.readOnlyHint);
    const configuredTools=JSON.parse(codex.match(/^enabled_tools = (\[.*\])$/m)[1]);
    assert.deepEqual([...configuredTools].sort(),tools.map(t=>t.name).sort(),
      "generated terminal toolset must include every exposed connector tool");
    assert(names.connector_restore_prompt.annotations.destructiveHint);
    assert(
      names.connector_exec.annotations.destructiveHint &&
        !names.connector_exec.annotations.readOnlyHint &&
        names.connector_read_screen.annotations.readOnlyHint,
    );
    const listed = await mcp.tool("connector_list");
    assert.equal(listed.securecrt.length, 2);
    assert.deepEqual(listed.openssh, []);
    const target = listed.securecrt[0];
    assert.equal(target.target, target.id);
    assert.equal(target.handle_kind, "discovery");
    assert.equal(target.requires_open, true);
    for (const [tool, params] of [
      ["connector_exec", { command: "printf hello" }],
      ["connector_exec_batch", { commands: ["printf hello"] }],
      ["connector_get_status", {}],
      ["connector_heartbeat", {}],
      ["connector_close", {}],
    ]) {
      const error = await mcp.tool(tool, { session_id: target.id, ...params }, true);
      assert.equal(error.error.data.error_code, "attachment_required");
      assert.equal(error.error.data.sent, false);
      assert.match(error.error.data.action, /connector_open/);
    }
    assert.equal(bridge.sent.length, 0);
    const opened = await mcp.tool("connector_open", {
      backend: "securecrt", target: target.target, mode: "exec",
    });
    assert.equal(opened.handle_kind, "attachment");
    assert.equal(opened.requires_open, false);
    let sid = opened.session_id;
    const exec = (command, extra = {}) =>
      mcp.tool("connector_exec", {
        session_id: sid,
        command,
        mode: "posix",
        timeout_ms: 5000,
        wait_ms: 10000,
        ...extra,
      });
    const job = await exec("printf hello", { operation_id: "dedup" });
    assert.equal(job.state, "completed");
    assert.equal(job.text, "hello\n");
    assert.equal(job.begin_marker_observed, true);
    assert.equal(job.end_marker_observed, true);
    assert.equal(job.execution_state, "completed");
    assert.equal(job.exit_code_source, "posix_marker");
    for (const backend of [undefined, "securecrt"]) {
      const receipt = await mcp.tool("connector_get_status", {operation_id:"dedup", backend});
      assert.equal(receipt.command_id, job.command_id);
      assert.equal(receipt.backend, "securecrt");
    }
    const missing = await mcp.tool("connector_get_status", {operation_id:"dedup",backend:"openssh"}, true);
    assert.equal(missing.error.data.error_code, "operation_not_found");
    assert.equal(missing.error.data.sent, null);
    await mcp.tool("connector_get_status", {command_id:job.command_id,operation_id:"dedup"}, true);
    assert.equal(bridge.sent.length, 1);
    const metrics = await mcp.tool("connector_metrics");
    assert.equal(metrics.backend, "all");
    assert.equal(metrics.commands, 1);
    assert.equal(metrics.backends.openssh.commands, 0);
    assert.equal(metrics.backends.securecrt.sessions, 1);
    assert.equal(metrics.backends.securecrt.completed, 1);
    assert.equal(metrics.backends.securecrt.retained_output_bytes, 6);
    assert(metrics.backends.securecrt.bridge.bridge_rpc_calls > 0);
    assert(!JSON.stringify(metrics).includes(sid));
    assert(!JSON.stringify(metrics).includes("hello"));
    const screenWire = await mcp.request("tools/call", {name: "connector_read_screen",
      arguments: {session_id:sid,context_only:true}});
    assert.equal(screenWire.result.structuredContent.text, "");
    assert.equal(screenWire.result.structuredContent.screen_token, "test-token");
    assert.deepEqual(screenWire.result.structuredContent,
      JSON.parse(screenWire.result.content[0].text));
    const beforeRestore = bridge.sent.length;
    const unsupported = await mcp.tool("connector_restore_prompt", {session_id:sid,
      confirmed_idle:true,screen_token:"test-token",expected_prompt:"user$"}, true);
    assert.equal(unsupported.error.data.sent,false);
    assert.equal(bridge.sent.length,beforeRestore);
    const count = bridge.sent.length;
    assert.equal(
      (await exec("printf hello", { operation_id: "dedup" })).command_id,
      job.command_id,
    );
    assert.equal(bridge.sent.length, count);
    await mcp.tool(
      "connector_exec",
      {
        session_id: sid,
        command: "printf other",
        mode: "posix",
        operation_id: "dedup",
      },
      true,
    );
    assert.equal(bridge.sent.length, count);
    const policyDenied = await exec("systemctl restart test-only");
    assert.equal(policyDenied.state, "rejected");
    assert.equal(policyDenied.sent, false);
    assert.equal(bridge.sent.length, count, "policy denial sent input");
    for (const extra of [
      { timeout_ms: 0 },
      { max_bytes: 0 },
      { wait_ms: 60001 },
    ]) {
      const r = await mcp.tool(
        "connector_exec",
        { session_id: sid, command: "printf hello", mode: "posix", ...extra },
        true,
      );
      assert.equal(r.error.data.sent, false);
    }
    await mcp.tool(
      "connector_stream_write",
      { session_id: sid, text: "secret" },
      true,
    );
    let large = await exec("large-output");
    assert(large.truncated);
    const page = await mcp.tool("connector_read", {
      command_id: large.command_id,
      max_bytes: 4,
    });
    assert.equal(page.text, "中");
    assert.equal(page.next_cursor, 3);
    await mcp.tool(
      "connector_read",
      { command_id: large.command_id, cursor: 1 },
      true,
    );
    let slow = await exec("slow-command", { wait_ms: 0, timeout_ms: 4000 });
    const busy = await mcp.tool(
      "connector_exec",
      { session_id: sid, command: "printf later", mode: "posix" },
      true,
    );
    assert.equal(busy.error.data.sent, false);
    await mcp.tool("connector_interrupt", { command_id: slow.command_id });
    assert.equal((await mcp.done(slow.command_id)).state, "cancelled");
    assert.equal(bridge.interrupts.length, 1);
    async function acknowledge() {
      const view = await mcp.tool("connector_read_screen", { session_id: sid });
      await mcp.tool("connector_acknowledge", {
        session_id: sid,
        confirmed_idle: true,
        screen_token: view.screen_token,
        expected_prompt: "user$",
      });
      sid = (
        await mcp.tool("connector_open", {
          backend: "securecrt",
          target: listed.securecrt[0].id,
          mode: "exec",
        })
      ).session_id;
    }
    await acknowledge();
    await sleep(100);
    assert.equal(
      (await mcp.tool("connector_get_status", { command_id: slow.command_id }))
        .requires_idle_ack,
      false,
      "cancelled+ack job overwritten by late runner",
    );
    const timed = await exec("slow-command", { timeout_ms: 1000 });
    assert.equal(timed.state, "timed_out");
    assert.equal(bridge.interrupts.length, 1, "automatic timeout interrupt");
    const marker = bridge.sent.at(-1).match(/MCP_END_[0-9a-f]{32}/)[0];
    const originalMethod = bridge.method.bind(bridge);
    const priorSends = bridge.sent.length;
    let screen = {
      session: target.id, unresolved: { capture_id: timed.command_id },
      current_line: "user$", text: "", screen_token: "fixture-only",
    };
    bridge.method = async (name, p) => name === "read_screen" ? screen : originalMethod(name, p);
    async function inspect(overrides) {
      screen = {...screen, ...overrides};
      return mcp.tool("connector_read_screen", {session_id:sid,context_only:true});
    }
    const full = marker + " 7\r\nuser$";
    for (const text of [marker + " 7", "echo " + full, marker + " 256\n", marker + " +7\n",
      marker + " 0 extra\n", marker + " 7\n" + full]) {
      assert.equal((await inspect({text})).late_completion, undefined);
    }
    assert.equal((await inspect({text:full,session:"different"})).late_completion, undefined);
    assert.equal((await inspect({session:target.id,unresolved:{capture_id:"unrelated"}})).late_completion, undefined);
    const view = await inspect({unresolved:{capture_id:timed.command_id}});
    assert.equal(view.text, "");
    assert.equal(view.late_completion.exit_code, 7);
    assert.equal(view.late_completion.command_id, timed.command_id);
    const late = await mcp.tool("connector_get_status", {operation_id:timed.operation_id});
    assert.equal(late.state, "timed_out");
    assert.equal(late.exit_code, null);
    assert(late.capture_may_be_incomplete && late.requires_idle_ack);
    assert.equal(late.late_completion.exit_code, 7);
    assert(!JSON.stringify(late).includes(marker));
    const timeoutCounts = (await mcp.tool("connector_metrics")).backends.securecrt;
    assert.equal(timeoutCounts.timed_out, 1);
    assert.equal(timeoutCounts.late_completions, 1);
    assert.equal(timeoutCounts.requires_idle_ack, 1);
    await mcp.tool("connector_exec", {session_id:sid,command:"printf blocked"}, true);
    assert.equal(bridge.sent.length, priorSends);
    assert.equal(bridge.interrupts.length, 1);
    bridge.method = originalMethod;
    await acknowledge();
    assert.equal(
      (await mcp.tool("connector_get_status", { command_id: timed.command_id }))
        .requires_idle_ack,
      false,
      "acknowledged job still asks idle acknowledgement",
    );
    const prompt = await exec("printf prompt", {
      mode: "prompt",
      expected_prompt: "user$",
      wait_for: "user$",
    });
    assert.equal(prompt.state, "completed");
    assert.equal(prompt.exit_code, null);
    const snap = await exec("printf snapshot", {
      mode: "snapshot",
      expected_prompt: "user$",
    });
    assert.equal(snap.state, "unknown");
    assert(snap.requires_idle_ack);
    await mcp.tool(
      "connector_exec",
      { session_id: sid, command: "printf blocked", mode: "posix" },
      true,
    );
    await acknowledge();
    bridge.protocol = 1;
    assert(
      (await mcp.tool("connector_list")).securecrt_error.includes("protocol"),
    );
    bridge.protocol = 2;
    bridge.oversized = true;
    assert((await mcp.tool("connector_list")).securecrt_error);
    bridge.oversized = false;
    await mcp.close();
    mcp = null;
    fs.writeFileSync(
      config,
      fs
        .readFileSync(config, "utf8")
        .replace('file = "audit.jsonl"', 'file = "missing/audit.jsonl"'),
    );
    mcp = await new MCP(binary, env).start();
    sid = (
      await mcp.tool("connector_open", {
        backend: "securecrt",
        target: listed.securecrt[0].id,
        mode: "exec",
      })
    ).session_id;
    const before = bridge.sent.length,
      denied = await exec("printf audit");
    assert.equal(denied.state, "rejected");
    assert.equal(bridge.sent.length, before, "audit failed open");
    await mcp.close();
    mcp = null;
    const records = fs
      .readFileSync(path.join(home, "audit.jsonl"), "utf8")
      .trim()
      .split("\n")
      .map(JSON.parse);
    assert(records.some((r) => r.event === "terminal_state"));
    assert(records.every((r) => r.command === undefined || r.command === null));
    console.log(
      "PASS: compiled MCP, tool annotations, policy/parameter gates, idempotency, UTF-8, busy, cancellation, prompt/snapshot, timeout no interrupt, malformed bridge frames, fail-closed audit, upgrade/config",
    );
  } finally {
    if (mcp) await mcp.close();
    await f.close();
  }
}
if (require.main === module)
  run(path.resolve(process.argv[2])).catch((e) => {
    console.error(e);
    process.exitCode = 1;
  });
module.exports = { run };
