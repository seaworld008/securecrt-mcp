#!/usr/bin/env node
"use strict";
const fs = require("node:fs"),
  path = require("node:path"),
  os = require("node:os"),
  crypto = require("node:crypto"),
  {
    MCP,
    FakeBridge,
    assert,
    command,
    readJSON,
    writeJSON,
    sleep,
  } = require("./node_harness");
class FileAdapter {
  constructor(root, token, instance = crypto.randomUUID()) {
    this.instance = instance;
    this.directory = path.join(root, "instances", this.instance);
    fs.mkdirSync(this.directory, { recursive: true });
    this.token = token;
    this.fake = new FakeBridge();
    this.calls = [];
    this.blockedUntil = 0;
    this.gapSeconds = 0;
    this.working = false;
    this.publish();
    this.timer = setInterval(
      () => this.tick().catch((e) => (this.error = e)),
      2,
    );
  }
  publish() {
    writeJSON(path.join(this.directory, "ready.tmp"), {
      protocol_version: 2,
      bridge_instance: this.instance,
      last_poll_ms: Date.now(),
    });
    try {
      fs.renameSync(
        path.join(this.directory, "ready.tmp"),
        path.join(this.directory, "ready.json"),
      );
    } catch (e) {
      if (e.code !== "EPERM" && e.code !== "EACCES") throw e;
    }
  }
  pause(kind, seconds) {
    this.blockedUntil = Date.now() + seconds * 1000;
    const ready = path.join(this.directory, "ready.json");
    if (kind === "incomplete-json") fs.writeFileSync(ready, "{");
    else fs.rmSync(ready, { force: true });
  }
  async tick() {
    if (this.working) return;
    this.working = true;
    try {
      if (Date.now() >= this.blockedUntil) this.publish();
      for (const name of fs
        .readdirSync(this.directory)
        .filter((x) => x.endsWith(".request.json"))) {
        const file = path.join(this.directory, name),
          q = readJSON(file);
        fs.unlinkSync(file);
        assert.equal(q.token, this.token);
        assert(q.deadline_ms > Date.now());
        const response = {
          protocol_version: 2,
          bridge_instance: this.instance,
          id: q.id,
          ok: false,
          result: null,
          error: null,
        };
        try {
          this.calls.push(q.method);
          let result =
            q.method === "list_sessions"
              ? {
                  sessions: [
                    { id: this.instance + "/session/1", connected: true },
                  ],
                }
              : await this.fake.method(q.method, q.params);
          if (q.method === "attach")
            result.attachment_id = this.instance + "/attachment/1";
          if (q.method === "prepare_and_begin" && this.gapSeconds)
            this.pause(this.gapKind, this.gapSeconds);
          response.result = result;
          response.ok = true;
        } catch (e) {
          response.error = e.message;
        }
        const tmp = path.join(this.directory, q.id + ".response.tmp");
        writeJSON(tmp, response);
        fs.renameSync(tmp, path.join(this.directory, q.id + ".response.json"));
      }
    } finally {
      this.working = false;
    }
  }
  close() {
    clearInterval(this.timer);
    assert(!this.error, this.error?.message);
  }
}
async function ambiguousReceipt(binary) {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "securecrt-receipts-")),
    env = { ...process.env, SECURECRT_MCP_HOME: home },
    adapters = new Map(), ids = new Map();
  let m;
  try {
    assert.equal((await command(binary, ["init"], env)).code, 0);
    const config = path.join(home, "config.toml");
    fs.writeFileSync(config, fs.readFileSync(config, "utf8")
      .replace('mode = "client"', 'mode = "unrestricted"'));
    for (const backend of ["securecrt", "xshell"]) {
      const file = path.join(home, backend === "securecrt" ? "bridge.json" : "xshell_bridge.json");
      const secret = readJSON(fs.existsSync(file) ? file : path.join(home, "bridge.json"));
      secret.ipc_dir = path.join(home, backend + "-receipts");
      writeJSON(file, secret);
      adapters.set(backend, new FileAdapter(secret.ipc_dir, secret.token));
    }
    m = await new MCP(binary, env).start();
    const operation_id = "same-operation";
    for (const [backend, adapter] of adapters) {
      const { session_id } = await m.tool("connector_open", {
        backend, target: adapter.instance + "/session/1", mode: "exec",
      });
      const receipt = await m.tool("connector_exec", {
        session_id, operation_id, command: "printf receipt", mode: "posix", wait_ms: 5000,
      });
      assert.equal(receipt.state, "completed");
      ids.set(backend, receipt.command_id);
      await m.tool("connector_close", { session_id });
    }
    const failed = (await m.tool("connector_get_status", { operation_id }, true)).error.data;
    assert.equal(failed.error_code, "operation_ambiguous");
    assert.equal(failed.sent, null);
    assert.equal(new Set(ids.values()).size, 2);
    for (const [backend, command] of ids) {
      const receipt = await m.tool("connector_get_status", { backend, operation_id });
      assert.equal(receipt.command_id, command);
      assert.equal(receipt.backend, backend);
      assert.equal(adapters.get(backend).fake.sent.length, 1);
    }
    const metrics = await m.tool("connector_metrics");
    assert.equal(metrics.commands, 2);
    assert.equal(metrics.sessions, 0);
    assert.equal(metrics.backends.securecrt.commands, 1);
    assert.equal(metrics.backends.xshell.commands, 1);
    console.log("PASS: backend-scoped operation receipts survive detach without cross-routing");
  } finally {
    if (m) await m.close();
    for (const adapter of adapters.values()) adapter.close();
    fs.rmSync(home, { recursive: true, force: true });
  }
}

async function run(binary) {
  for (const backend of ["securecrt", "xshell"])
    for (const gap of ["missing", "incomplete-json"]) {
      const home = fs.mkdtempSync(path.join(os.tmpdir(), "securecrt-file-")),
        env = { ...process.env, SECURECRT_MCP_HOME: home };
      let m, a, b;
      try {
        assert.equal((await command(binary, ["init"], env)).code, 0);
        const cfg = path.join(home, "config.toml");
        fs.writeFileSync(
          cfg,
          fs
            .readFileSync(cfg, "utf8")
            .replace('mode = "client"', 'mode = "unrestricted"'),
        );
        const secretFile = path.join(
            home,
            backend === "securecrt" ? "bridge.json" : "xshell_bridge.json",
          ),
          // Mac init intentionally does not deploy an Xshell endpoint. This is an
          // explicitly constructed developer fixture, not a production fallback.
          secret = readJSON(
            fs.existsSync(secretFile)
              ? secretFile
              : path.join(home, "bridge.json"),
          ),
          ipc = path.join(home, backend + "-fixture-ipc");
        secret.ipc_dir = ipc;
        writeJSON(secretFile, secret);
        a = new FileAdapter(ipc, secret.token);
        b = new FileAdapter(ipc, secret.token);
        m = await new MCP(binary, env).start();
        const discovery = (await m.tool("connector_list"))[backend];
        const binding = discovery.find((s) => s.id === a.instance + "/session/1");
        assert(binding && binding.handle_kind === "discovery" && binding.requires_open);
        assert.equal(binding.target, binding.id);
        const sid = (
          await m.tool("connector_open", {
            backend,
            target: binding.target,
            mode: "exec",
          })
        ).session_id;
        a.gapKind = gap;
        a.gapSeconds = 0.08;
        let v = await m.tool("connector_exec", {
          session_id: sid,
          command: "printf route-once",
          mode: "posix",
          timeout_ms: 2000,
          wait_ms: 3000,
        });
        if (["running", "starting"].includes(v.state))
          v = await m.done(v.command_id);
        assert.equal(v.state, "completed");
        assert.equal(v.exit_code, 0);
        assert.equal(a.fake.sent.length, 1);
        assert.equal(b.fake.sent.length, 0);
        assert(a.calls.includes("poll_bulk") || a.calls.includes("poll"));
        assert(
          !b.calls.some((x) =>
            ["poll_bulk", "poll", "prepare_and_begin", "begin"].includes(x),
          ),
        );
        a.pause("missing", 2);
        const before = [...b.calls];
        await m.tool("connector_read_screen", { session_id: sid }, true);
        assert.deepEqual(b.calls, before, "offline route substituted");
        const calls = a.calls.length;
        const stats = await m.tool("connector_metrics");
        const local = stats.backends[backend];
        assert.equal(local.commands, 1);
        assert.equal(local.completed, 1);
        assert.equal(stats.commands, 1);
        assert.equal(stats.backends.openssh.commands, 0);
        assert.equal(local.bridge.transport, "file_ipc");
        assert.equal(local.bridge.pool_lanes, 1);
        assert.equal(local.bridge.lane_scope, "per_instance");
        assert(local.bridge.bridge_rpc_failures >= 1);
        assert.equal(a.calls.length, calls, "metrics must not issue terminal RPCs");
        assert.deepEqual(b.calls, before);
        console.log(
          "PASS: " +
            backend +
            " / " +
            gap +
            " publication gap, original route one send, offline fails closed",
        );
      } finally {
        if (m) await m.close();
        if (a) a.close();
        if (b) b.close();
        fs.rmSync(home, { recursive: true, force: true });
      }
    }
  await ambiguousReceipt(binary);
  const home=fs.mkdtempSync(path.join(os.tmpdir(),"securecrt-mixed-"));
  const env={...process.env,SECURECRT_MCP_HOME:home};
  let m,a,b;
  try {
    assert.equal((await command(binary,["init"],env)).code,0);
    const secret=readJSON(path.join(home,"bridge.json"));
    secret.ipc_dir=path.join(home,"mixed-ipc");
    writeJSON(path.join(home,"bridge.json"),secret);
    a=new FileAdapter(secret.ipc_dir,secret.token,"00000000-0000-4000-8000-000000000001");
    b=new FileAdapter(secret.ipc_dir,secret.token,"ffffffff-ffff-4fff-8fff-ffffffffffff");
    const method=b.fake.method.bind(b.fake);
    b.fake.method=async(name,params)=>{
      if(name==="restore_prompt") return {restored:true,sent:true};
      const result=await method(name,params);
      if(name==="ping") result.capabilities.push("restore_prompt");
      return result;
    };
    m=await new MCP(binary,env).start();
    const session=(await m.tool("connector_open",{backend:"securecrt",target:b.instance+"/session/1",mode:"exec"})).session_id;
    const oldCalls=[...a.calls];
    const result=await m.tool("connector_restore_prompt",{session_id:session,confirmed_idle:true,screen_token:"test-token",expected_prompt:"user$"});
    assert.equal(result.restored,true);
    assert(b.calls.includes("ping") && b.calls.includes("restore_prompt"));
    assert.deepEqual(a.calls,oldCalls,"recovery must query only its bound instance");
    console.log("PASS: mixed-version recovery capability probe stays bound to the target instance");
  } finally {
    if(m) await m.close();
    if(a) a.close();
    if(b) b.close();
    fs.rmSync(home,{recursive:true,force:true});
  }
}
if (require.main === module)
  run(process.argv[2]).catch((e) => {
    console.error(e);
    process.exitCode = 1;
  });
module.exports = { run, FileAdapter };
