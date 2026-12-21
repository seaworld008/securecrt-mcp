#!/usr/bin/env node
"use strict";
// Compiled MCP + actual Windows adapter on an in-memory, two-tab SDK double.
// No native windows, user profiles, login processes, or terminal input.
const { MCP, fixture, assert, ROOT, hash, sleep } = require("./node_harness");
const vm = require("node:vm"), fs = require("node:fs"), path = require("node:path");

async function checkedFixture(binary, configure = () => {}) {
  const f = await fixture(binary, { persistent: true });
  const source = path.join(ROOT, "bridge/windows_bridge.js");
  const ctx = vm.createContext({});
  vm.runInContext(fs.readFileSync(source, "utf8"), ctx);
  let now = Date.now();
  ctx.mcpNow = () => now;
  const tabs = [1, 2].map(index => {
    const screen = {
      CurrentRow: 2, CurrentColumn: 7, Columns: 96, Rows: 2,
      Synchronous: false, IgnoreEscape: false, MatchIndex: 0,
      prompt: "test$ ", lines: [], sends: [], notice: "idle",
      identity: ["fixture-" + index, "test", "lab"],
      Get2(start, column, end, last) {
        return [this.notice, this.prompt].slice(start-1, end).map(s=>s.slice(column-1, last)).join("\n");
      },
      Send(text) {
        this.sends.push(text);
        const marker = text.match(/MCP_BEGIN_([a-f0-9]{32})/);
        assert(marker, "Only synthetic POSIX jobs are admitted");
        const output = text.includes("command uname -n")
          ? this.identity.slice(0, text.includes("MCP_TARGET_ENV") ? 3 : 2)
          : this.nextOutput || ["answer-" + index];
        this.lines = this.blocked ? [] : [marker[0], ...output, "", "MCP_END_" + marker[1] + " 0"];
        this.notice = "complete " + this.sends.length;
      },
      ReadString() {
        this.MatchIndex = this.lines.length ? 1 : 0;
        return this.lines.shift() || "";
      },
    };
    return { Index: index, Caption: "same-proxy", Screen: screen, Session: {
      Connected: true, Config: { GetOption: () => "same-profile" }
    }};
  });
  const host = { Version: "9.5.0", GetTabCount: () => tabs.length, GetTab: n => tabs[n-1],
    Sleep: () => {} };
  const adapter = new ctx.McpWindowsAdapter(host, "securecrt", "test-instance", {}, hash(source));
  f.bridge.handle = (socket, line) => {
    const request = JSON.parse(line);
    now = Math.max(now, Date.now());
    const response = adapter.request(request, f.bridge.token);
    response.persistent = request.keep_alive && response.ok;
    socket.write(JSON.stringify(response) + "\n");
  };
  configure(f, adapter);
  const m = await new MCP(binary, f.env).start();
  const listed = await m.tool("connector_list");
  const sessions = [];
  for (const row of listed.securecrt) {
    sessions.push((await m.tool("connector_open", { backend: "securecrt", target: row.target, mode: "exec" })).session_id);
  }
  const identity = (n = 0) => ({ host: "fixture-" + (n+1), user: "test", environment: "lab",
    environment_source: "shell_variable" });
  let sequence = 0;
  async function params(n = 0) {
    const session_id = sessions[n];
    const screen = await m.tool("connector_read_screen", { session_id, context_only: true });
    return { session_id, screen_token: screen.screen_token, confirmed_idle: true, authorize_probe: true,
      operation_id: "probe-" + ++sequence, expected: identity(n) };
  }
  async function verify(n = 0) {
    const data = await params(n);
    const result = await m.tool("connector_verify_target", data);
    assert.equal(result.verification?.eligible, true, result.error_code);
    assert.equal(result.text, "");
    return { verification_id: result.command_id, identity: data.expected };
  }
  return { f, m, adapter, tabs, sessions, identity, params, verify, advance(ms) { now += ms; },
    async close() { try { await m.close(); } finally { await f.close(); } } };
}

async function run(binary) {
  const t = await checkedFixture(binary);
  try {
    const { m, tabs, sessions, params, verify } = t;
    const first = tabs[0].Screen, second = tabs[1].Screen;
    const data = await params();
    const session_id = sessions[0];
    const exec = (proof, id) => ({ session_id, expected_target: proof, command: "printf checked",
      mode: "posix", operation_id: id });
    for (const field of ["confirmed_idle", "authorize_probe"]) {
      const refused = await m.tool("connector_verify_target", { ...data, [field]: false }, true);
      assert.equal(refused.error.data.sent, false);
    }
    assert.equal(first.sends.length + second.sends.length, 0);
    const bad = await m.tool("connector_verify_target", { ...data,
      expected: { ...data.expected, user: "different" } });
    assert.equal(bad.sent, true);
    assert.equal(bad.error_code, "target_unverified");
    assert.equal(bad.verification.matched, false);
    assert.equal(bad.text, "");
    assert(!JSON.stringify(bad).includes("fixture-1"));
    assert.equal(first.sends.length, 1);
    const checked = await verify();
    const changed = await m.tool("connector_exec", { ...exec(checked, "different-tab"),
      session_id: sessions[1] }, true);
    assert.equal(changed.error.data.error_code, "target_changed");
    assert.equal(changed.error.data.sent, false);
    const different = { ...checked, identity: { ...checked.identity, environment: "different" } };
    assert.equal((await m.tool("connector_exec", exec(different, "drift"), true)).error.data.sent, false);
    first.notice = "different jump, identical prompt";
    const stale = await m.tool("connector_exec", exec(checked, "screen-drift"));
    assert.equal(stale.sent, false);
    assert.equal(stale.error_code, "stale_screen");
    assert.equal(first.sends.length, 2);
    const proof = await verify();
    const request = exec(proof, "one-send");
    const [one, two] = await Promise.all([m.tool("connector_exec", request), m.tool("connector_exec", request)]);
    assert.equal(one.state, "completed");
    assert.equal(one.command_id, two.command_id);
    assert.equal(first.sends.length, 4);
    const used = await m.tool("connector_exec", exec(proof, "reuse"), true);
    assert.equal(used.error.data.error_code, "verification_expired");
    const typedProof = await verify();
    first.prompt = "test$ typed"; first.CurrentColumn = 12;
    assert.equal((await m.tool("connector_exec", exec(typedProof, "typed"))).sent, false);
    assert.equal(first.sends.length, 5);
    assert.equal(second.sends.length, 0);
    first.prompt="test$ "; first.CurrentColumn=7;
    const observed=await verify(), prior=first.notice;
    first.notice="a different shell was observed";
    const frame=await m.tool("connector_read_screen",{session_id,context_only:true});
    assert.equal(frame.probe_frame_unchanged,false);
    first.notice=prior;
    const old=await m.tool("connector_get_status",{command_id:observed.verification_id});
    assert.equal(old.verification.eligible,false);
    assert.equal(old.verification.invalidation_reason,"observed_frame_change");
    const denied=await m.tool("connector_exec",exec(observed,"came-back"),true);
    assert.equal(denied.error.data.error_code,"verification_expired");
    assert.equal(first.sends.length,6);
    const schema = await m.tool("connector_open", {backend:"securecrt", target:"ignored", mode:"observe"}, true);
    assert.equal(schema.error.data.error_code, "invalid_open_mode");
    assert.deepEqual(schema.error.data.allowed, ["exec"]);
    const privateValue = "synthetic-private-value";
    const invalid = await m.tool("connector_exec", { ...request, mode: privateValue }, true);
    assert(!JSON.stringify(invalid).includes(privateValue));
    console.log("PASS: compiled strict probe, identity and frame drift, duplicate race, no input on inspection, error redaction");
  } finally { await t.close(); }
  for (const reason of ["policy", "wrong-source"]) {
    const t = await checkedFixture(binary, (f, adapter) => {
      if (reason === "wrong-source") adapter.sourceHash = "0".repeat(64);
      else {
        const cfg = path.join(f.home, "config.toml");
        fs.writeFileSync(cfg, fs.readFileSync(cfg, "utf8")
          .replace("custom_deny_patterns = []", 'custom_deny_patterns = ["uname"]'));
      }
    });
    try {
      const result = await t.m.tool("connector_verify_target", await t.params(), reason === "wrong-source");
      const d = result.error?.data || result;
      assert.equal(d.sent, false);
      assert.equal(d.error_code, reason === "policy" ? "custom_deny_rule" : "unsupported_capability");
      assert.equal(t.tabs[0].Screen.sends.length, 0);
    } finally { await t.close(); }
  }
  console.log("PASS: identity probe respects configured denials and refuses mismatched native source");
  const group = await checkedFixture(binary);
  try {
    const { m, tabs, sessions, verify } = group;
    const targets = [];
    for (let n = 0; n < 2; n++) targets.push({ session_id:sessions[n], expected_target:await verify(n) });
    const batch = { operation_id:"mixed", targets, check:"uptime", confirmed_read_only:true,
      concurrency:2, timeout_ms:1500 };
    for (const change of [{check:"uptime; echo ignored"}, {command:"pwd"}, {confirmed_read_only:false},
      {targets:[targets[0],targets[0]]}, {concurrency:5}]) {
      const refusal = await m.tool("connector_exec_multi", { ...batch, ...change }, true);
      assert.equal(refusal.error.data.sent, false);
    }
    assert(tabs.every(t=>t.Screen.sends.length === 1));
    tabs[0].Screen.blocked = true;
    const start = await m.tool("connector_exec_multi", batch);
    assert.equal(start.batch_id,"securecrt/multi/mixed");
    const get = () => m.tool("connector_get_batch_status", {batch_id:start.batch_id});
    const until = Date.now()+6000;
    let state = start, early = false;
    while (state.state === "running" && Date.now() < until) {
      await sleep(15);
      state = await get();
      if (state.state === "running" && state.results.some(r=>r.index===1 && r.state==="completed")) early=true;
    }
    assert(early,"a slow target suppressed the healthy peer");
    assert.equal(state.state,"completed_with_errors");
    assert.equal(state.results.length,2);
    assert(state.results.every(r=>r.target_elapsed_us>0 && r.sent===true));
    assert.equal(state.results.find(r=>r.index===0).error_code,"capture_timeout");
    assert.equal(state.results.find(r=>r.index===1).exit_code,0);
    assert.deepEqual(await m.tool("connector_exec_multi",batch),state);
    const conflict = await m.tool("connector_exec_multi",{...batch,check:"kernel"},true);
    assert.equal(conflict.error.data.error_code,"operation_conflict");
    assert(tabs.every(t=>t.Screen.sends.length===2));
    assert.equal((await m.tool("connector_metrics")).backends.securecrt.requires_idle_ack,1);
    console.log("PASS: fixed checks only, independently verified targets, partial progress, timeout quarantine, no duplicate sends");
  } finally { await group.close(); }
}
if (require.main === module) run(process.argv[2]).catch((e)=>{console.error(e);process.exitCode=1;});
module.exports = { checkedFixture, run };
