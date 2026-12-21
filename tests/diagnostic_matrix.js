#!/usr/bin/env node
"use strict";
// Isolated file registry. No native windows or SSH. All identities are synthetic.
const fs = require("node:fs");
const path = require("node:path");
const crypto = require("node:crypto");
const { MCP, ROOT, assert, fixture, readJSON, writeJSON, hash, sleep } = require("./node_harness");
const { FileAdapter } = require("./file_transport_fault_smoke");

async function run(binary) {
  const f = await fixture(binary, { persistent:true });
  const file = path.join(f.home, "bridge.json"), secret = readJSON(file);
  const config = path.join(f.home, "config.toml");
  fs.writeFileSync(config, fs.readFileSync(config, "utf8").replace("request_timeout_ms = 5000","request_timeout_ms = 2000"));
  const ipc = secret.ipc_dir = path.join(f.home, "native-fixture");
  writeJSON(file, secret);
  const host = 402424242;
  const current = new FileAdapter(ipc, secret.token);
  const original = current.fake.method.bind(current.fake);
  const identity = {
    host_pid: host, script_engine:"JScript", backend:"securecrt",
    bridge_version:(await original("ping", {})).bridge_version,
    adapter_sha256:hash(path.join(ROOT,"bridge/windows_bridge.js")),
  };
  current.registration = { ...identity };
  current.publish();
  current.fake.method = async (name,p) => {
    if (name === "checked_begin") {
      assert.equal(p.guard.screen_token,"test-token");
      return {...await original("prepare_and_begin",p), checked:true};
    }
    const result = await original(name,p);
    if (name==="ping") {
      Object.assign(result, identity, { active_captures:0, unresolved_sessions:[],
        securecrt_version:"9.5.1 synthetic-private-diagnostic-suffix" });
      result.capabilities.push("checked_begin");
    }
    return result;
  };
  const others = [];
  function publish(extra) {
    const id = crypto.randomUUID(), dir = path.join(ipc,"instances",id);
    fs.mkdirSync(dir);
    const ready = path.join(dir,"ready.json");
    if (extra === null) fs.writeFileSync(ready,"{");
    else writeJSON(ready,{protocol_version:2,bridge_instance:id,last_poll_ms:Date.now(),...extra});
    others.push({dir,id,ready});
    return ready;
  }
  let m;
  try {
    m = await new MCP(binary, f.env).start();
    const target = current.instance + "/session/1";
    const {session_id} = await m.tool("connector_open",{backend:"securecrt",mode:"exec",target});
    const request = async operation_id => {
      const screen = await m.tool("connector_read_screen",{session_id,context_only:true});
      return m.tool("connector_verify_target",{session_id,screen_token:screen.screen_token,
        operation_id, authorize_probe:true, confirmed_idle:true, timeout_ms:1500,
        expected:{host:"unused",user:"fixture",environment:"lab",environment_source:"operator_confirmed"}});
    };
    publish({protocol_version:9});
    publish({last_poll_ms:Date.now()-20000});
    publish({last_poll_ms:Date.now()+60000});
    publish({last_poll_ms:null,started_ms:Date.now()});
    publish(null);
    publish({bridge_instance:"other-fixture"});
    publish({host_pid:host+1}); // Published heartbeat, unresponsive process.
    const report = await m.tool("connector_doctor");
    const backend = report.backends.securecrt;
    assert.equal(backend.state,"partial");
    assert.deepEqual(backend.instances.map(x=>x.state).sort(),
      ["protocol_mismatch","heartbeat_expired","clock_skew","incomplete_heartbeat",
        "incomplete_heartbeat","identity_mismatch","probe_timeout","online"].sort());
    const healthy = backend.instances.find(x=>x.state==="online");
    assert.equal(healthy.strict_target,true);
    assert.equal(healthy.pid_match,true);
    assert.equal(healthy.registered_source_match,true);
    assert.equal(healthy.terminal_version,"9.5.1");
    assert.equal(report.backends.openssh.state,"local_only");
    assert.equal(report.backends.openssh.sessions,0);
    const data=JSON.stringify(report);
    for (const field of [secret.token,current.instance,session_id,"synthetic-private-diagnostic-suffix",...others.map(x=>x.id)])
      assert(!data.includes(field),"doctor exposed an untrusted label or identifier");
    assert.equal(current.fake.sent.length,0);
    assert(!current.calls.includes("list_sessions"));
    const discovery=await m.tool("connector_list");
    assert.deepEqual(discovery.securecrt.map(r=>r.target),[target]);
    assert.equal(discovery.securecrt[0].instance_ref,healthy.instance_ref);
    // Remove only the fixture's synthetic registrations. The retained
    // generation must survive a malformed or abandoned sibling.
    for (const {ready} of others) fs.unlinkSync(ready);
    const initial=await request("origin-good");
    assert.equal(initial.sent,true);
    assert.equal(initial.verification.matched,false);
    const duplicate = publish(identity);
    const denied=await request("origin-duplicate");
    assert.equal(denied.sent,false);
    assert.equal(denied.error_code,"target_changed");
    fs.unlinkSync(duplicate);
    for (const change of [{host_pid:host+1},{backend:"xshell"},{adapter_sha256:"0".repeat(64)}]) {
      current.registration={...identity,...change};
      current.publish();
      const bad=await request("origin-" + Object.keys(change)[0]);
      assert.equal(bad.sent,false);
      assert.equal(bad.error_code,"target_changed");
    }
    assert.equal(current.calls.filter(c=>c==="checked_begin").length,1);
    assert.equal(current.fake.sent.length,1);
    assert.equal(current.fake.interrupts.length,0);
    // An older adapter can claim a lookup, block past the native budget
    // and still publish a reply after its caller has stopped waiting.
    current.registration={...identity};
    current.publish();
    current.delayListOnce=1650;
    const before=current.calls.filter(v=>v==="list_sessions").length;
    const late=await m.tool("connector_list");
    assert.equal(late.securecrt.length,0);
    const files=()=>fs.readdirSync(current.directory).filter(n=>n.endsWith(".response.json"));
    await sleep(1200);
    assert.equal(files().length,0,"late read-only response was abandoned");
    assert(current.observedListBudget<=1350,"wire deadline exceeded the original discovery budget");
    assert.equal(current.calls.filter(v=>v==="list_sessions").length,before+1);
    assert.equal((await m.tool("connector_heartbeat",{session_id})).session,target);
    assert.equal(current.fake.sent.length,1);
    console.log("PASS: late discovery wire budget, original response retired without replay, same binding reused");
    console.log("PASS: mixed file registry, protocol/clock/partial/expired/stalled, diagnostic privacy, duplicate PID and changed registration refuse checked input");
  } finally {
    if (m) await m.close();
    current.close();
    await f.close();
  }
}
if (require.main === module) run(process.argv[2]).catch(e=>{console.error(e);process.exitCode=1;});
module.exports={run};
