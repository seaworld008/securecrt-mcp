#!/usr/bin/env node
"use strict";
// One retained compiled Engine, two synthetic tabs, no vendor UI, SSH or user home.
// Never log protocol frames, IDs, screen data, or the synthetic bridge secret.
const fs = require("node:fs");
const path = require("node:path");
const { MCP, fixture, sleep, args, hash, command, assert } = require("./node_harness");

async function resources(pid, home) {
  const files = fs.readdirSync(home, { recursive: true, withFileTypes: true })
    .filter((entry) => entry.isFile());
  const counts = {
    files: files.length,
    temporary: files.filter((f) => /\.(tmp|request\.json|response\.json)$/.test(f.name)).length,
  };
  if (process.platform === "win32") {
    const proc = await command("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command",
      "$p=Get-Process -Id " + Number(pid) +
      "; @{rss=$p.WorkingSet64; private_bytes=$p.PrivateMemorySize64; handles=$p.HandleCount; threads=$p.Threads.Count; cpu_ms=$p.TotalProcessorTime.TotalMilliseconds} | ConvertTo-Json -Compress"]);
    assert.equal(proc.code, 0);
    return { ...counts, ...JSON.parse(proc.stdout) };
  }
  if (process.platform === "linux") {
    const status = fs.readFileSync("/proc/" + pid + "/status", "utf8");
    return { ...counts, rss: Number(status.match(/VmRSS:\s+(\d+)/)[1]) * 1024,
      threads: Number(status.match(/Threads:\s+(\d+)/)[1]),
      handles: fs.readdirSync("/proc/" + pid + "/fd").length };
  }
  return { ...counts, rss: null, threads: null, handles: null };
}

function stats(times) {
  const sorted = [...times].sort((a,b) => a-b);
  const rank = (n) => sorted[Math.ceil(sorted.length * n / 100) - 1] ?? null;
  return { count: sorted.length, p50: rank(50), p95: rank(95), p99: rank(99), max: sorted.at(-1) };
}

async function run(binary, options) {
  const seconds = Number(options.seconds || 0);
  const rounds = Number(options.rounds || 1500);
  assert(Number.isInteger(seconds) && seconds >= 0 && seconds <= 72 * 3600);
  assert(Number.isInteger(rounds) && rounds >= 1 && rounds <= 2000);
  const output = path.resolve(options.output);
  const summary = { scope: "compiled MCP, isolated synthetic TCP bridge; no network/remote timings",
    binary_sha256: hash(binary), requested_seconds: seconds, requested_rounds: seconds ? null : rounds,
    started: new Date().toISOString(), samples: [], requests: 0, failure_count: 0,
    misroutes: 0, duplicates: 0, injected_read_disconnects: 0, recovered: 0 };
  fs.writeFileSync(output, JSON.stringify(summary), { flag: "wx" });
  const f = await fixture(binary, { persistent: true });
  const method = f.bridge.method.bind(f.bridge);
  const sent = new Set();
  f.bridge.method = async (name, p) => {
    if (name === "prepare_and_begin" || name === "begin") {
      const match = p.text.match(/isolated-(\d+)-(\d+)/);
      if (!match || f.bridge.bindings.get(p.attachment_id) !== "fake-instance/fake-session-" + match[1]) {
        summary.misroutes++;
        throw new Error("misroute");
      }
      if (sent.has(match[0])) {
        summary.duplicates++;
        throw new Error("duplicate");
      }
      sent.add(match[0]);
    }
    return method(name, p);
  };
  let m, round = 0;
  const latencies = { list: [], reuse: [], exec: [], receipt: [], duplicate: [] };
  async function call(kind, name, params) {
    const start = performance.now();
    summary.requests++;
    const result = await m.tool(name, params);
    if (kind) latencies[kind].push(Math.round((performance.now() - start) * 1000) / 1000);
    return result;
  }
  const begin = performance.now();
  const elapsed = () => (performance.now() - begin) / 1000;
  async function snapshot() {
    const statsBefore = await m.tool("connector_metrics");
    const native = statsBefore.backends.securecrt;
    summary.samples.push({ seconds: +elapsed().toFixed(3), ...await resources(m.process.pid, f.home),
      queue: m.pending.size, active: native.active, outstanding: native.requires_idle_ack,
      jobs: native.commands, ledger: native.operations, sockets: f.bridge.sockets.size });
    assert.equal(native.active + native.requires_idle_ack + m.pending.size + f.bridge.active.size, 0);
    assert.equal(native.operations, sent.size);
  }
  function write(state) {
    const elapsedSeconds = +elapsed().toFixed(3);
    Object.assign(summary, { state, elapsed_seconds: elapsedSeconds, rounds: round,
      unique_sends: sent.size, observed_sends: f.bridge.sent.length,
      requests_per_second: +(summary.requests / elapsedSeconds).toFixed(2),
      latency_ms: Object.fromEntries(Object.entries(latencies).map(([k,v]) => [k, stats(v)])) });
    fs.writeFileSync(output, JSON.stringify(summary, null, 2) + "\n");
  }
  try {
    m = await new MCP(binary, f.env).start();
    const sessions = [];
    for (const tab of (await call(null, "connector_list")).securecrt) {
      const opened = await call(null, "connector_open", { backend: "securecrt", target: tab.target, mode: "exec" });
      sessions.push(opened.session_id);
    }
    assert.equal(sessions.length, 2);
    await snapshot();
    let nextSample = 0, nextSend = 0, nextDisconnect = 600;
    while (seconds ? elapsed() < seconds : round < rounds) {
      if (seconds && elapsed() >= nextDisconnect) {
        // Lose only a read-only discovery reply. Never replay a command on failure.
        f.bridge.dropReply = true;
        const dropped = await call(null, "connector_list");
        assert.equal(dropped.securecrt.length, 0);
        summary.injected_read_disconnects++;
        nextDisconnect = elapsed() + 600;
      }
      const list = await call("list", "connector_list");
      assert.equal(list.securecrt.length, 2);
      summary.recovered = summary.injected_read_disconnects;
      const execute = !seconds || elapsed() >= nextSend;
      if (execute) nextSend = elapsed() + 150;
      await Promise.all(sessions.map(async (session_id, i) => {
        const target = list.securecrt[i].target;
        assert.equal((await call("reuse", "connector_heartbeat", { session_id })).session, target);
        if (!execute) return;
        const operation_id = "isolated-" + (i+1) + "-" + round;
        const p = { session_id, operation_id, command: "printf " + operation_id, mode: "posix", timeout_ms: 10000 };
        const initial = await call("exec", "connector_exec", p);
        assert.equal(initial.state, "completed");
        assert.equal(initial.exit_code, 0);
        assert.equal(initial.sent, true);
        assert.equal((await call("receipt", "connector_get_status", { operation_id })).command_id, initial.command_id);
        assert.equal((await call("duplicate", "connector_exec", p)).command_id, initial.command_id);
      }));
      round++;
      assert.equal(f.bridge.sent.length, sent.size);
      assert.equal(f.bridge.interrupts.length, 0);
      if (seconds ? elapsed() >= nextSample : round % 250 === 0) {
        await snapshot();
        nextSample = elapsed() + 300;
        write("running");
      }
      if (seconds) await sleep(Math.max(0, Math.min(10000, (seconds-elapsed()) * 1000)));
    }
    await snapshot();
    write("completed");
    console.log(JSON.stringify({ seconds: summary.elapsed_seconds, requests: summary.requests,
      sends: summary.unique_sends, latency_ms: summary.latency_ms }));
  } catch (error) {
    summary.failure_count++;
    summary.failure_kind = error.code === "ERR_ASSERTION" ? "assertion" : "controller";
    summary.failure_line = error.stack?.match(/operations_stability\.js:(\d+)/)?.[1];
    write("failed");
    throw new Error("Isolated run failed at line " + summary.failure_line + " (no replay)");
  } finally {
    try { if (m) await m.close(); } finally { await f.close(); }
  }
}
if (require.main === module) {
  const options = args();
  run(options._[0], options).catch((e) => { console.error(e); process.exitCode = 1; });
}
module.exports = { run, resources, stats };
