#!/usr/bin/env node
"use strict";
// Opt-in real elapsed time, actual MCP and JScript adapter, synthetic tabs only.
// No accelerated clock, login, terminal process, or per-user configuration.
const fs = require("node:fs"), path = require("node:path");
const { args, assert, hash, sleep, MCP, ROOT } = require("./node_harness");
const { checkedFixture } = require("./checked_target_contract");

async function run(options) {
  assert.equal(options.confirmed_isolated,"true");
  const binary = path.resolve(options._[0]), output = path.resolve(options.output);
  const report = {scope:"real elapsed time, compiled Engine, JScript SDK double, synthetic tabs",
    binary_sha256:hash(binary),adapter_sha256:hash(path.join(ROOT,"bridge/windows_bridge.js")),
    started:new Date().toISOString(),state:"running",checks:[],heartbeats:0};
  fs.writeFileSync(output, JSON.stringify(report), {flag:"wx"});
  const t = await checkedFixture(binary,f=>{
    const file=path.join(f.home,"config.toml");
    const cfg=fs.readFileSync(file,"utf8").replace("job_retention_sec = 3600","job_retention_sec = 60");
    assert(cfg.includes("job_retention_sec = 60"));
    fs.writeFileSync(file,cfg);
    // A third discovery target will remain unbound. Leave the two initial
    // bindings to the common controller, then add this one explicitly below.
  });
  let other;
  const {m,tabs,sessions}=t;
  const start=performance.now(),seconds=()=>+((performance.now()-start)/1000).toFixed(3);
  const save=()=>fs.writeFileSync(output,JSON.stringify(report,null,2)+"\n");
  const check=(name,code)=>{report.checks.push({name,seconds:seconds(),code});save();};
  const waitUntil=async s=>{while(seconds()<s)await sleep(Math.max(1,(s-seconds())*1000));};
  try {
    tabs.push({...tabs[1],Index:3,Screen:{...tabs[1].Screen,sends:[],lines:[]}});
    const listing=await m.tool("connector_list");
    assert.equal(listing.securecrt.length,3);
    const third=listing.securecrt[2].target;
    const op={session_id:sessions[0],operation_id:"wall-lease",mode:"posix",command:"printf fixed"};
    const initial=await m.tool("connector_exec",op);
    assert.equal(initial.state,"completed");
    const proof=await t.verify(0);
    const token=await t.params(0);
    other=await new MCP(binary,t.f.env).start();
    const unknown=await other.tool("connector_get_status",{operation_id:op.operation_id});
    assert.equal(unknown.sent,null);assert.equal(unknown.error_code,"operation_not_found");
    assert.equal((await other.tool("connector_heartbeat",{session_id:sessions[0]})).error_code,"stale_attachment");
    assert.equal((await m.tool("connector_get_status",{operation_id:op.operation_id})).command_id,initial.command_id);
    await other.close();other=null;
    check("new_engine_has_neither_receipt_nor_attachment",unknown.error_code);
    for(const at of [32,63,95,124,180,240,300,360,420,480,540,605]){
      await waitUntil(at);
      const hb=await m.tool("connector_heartbeat",{session_id:sessions[0]});
      assert.equal(hb.session,listing.securecrt[0].target);
      report.heartbeats++;
      if(at===32){
        const expired=await m.tool("connector_verify_target",token);
        assert.equal(expired.sent,false);assert.equal(expired.error_code,"stale_screen");
        check("screen_token_expired",expired.error_code);
        const prior=await m.tool("connector_get_status",{command_id:proof.verification_id});
        assert.equal(prior.verification.matched,true);
        assert.equal(prior.verification.eligible,false);
        assert.equal(prior.verification.consumed,false);
        const rejected=await m.tool("connector_exec",{...op,operation_id:"expired-proof",expected_target:proof});
        assert.equal(rejected.sent,false);assert.equal(rejected.error_code,"verification_expired");
        check("heartbeat_cannot_extend_identity_proof",rejected.error_code);
      }
      if(at===63){
        const missing=await m.tool("connector_get_status",{operation_id:op.operation_id});
        assert.equal(missing.expiry_reason,"retention_elapsed");
        assert.equal(missing.sent,null);assert.equal(missing.replay_blocked,true);
        const same=await m.tool("connector_exec",op);
        assert.equal(same.sent,null);assert.equal(same.command_id,initial.command_id);
        assert.equal(tabs[0].Screen.sends.length,2);
        check("output_expired_operation_retained",missing.expiry_reason);
      }
      if(at===124){
        const closed=await m.tool("connector_open",{backend:"securecrt",mode:"exec",target:third});
        assert.equal(closed.sent,false);assert.equal(closed.error_code,"stale_session");
        const current=await m.tool("connector_list");
        assert(!current.securecrt.some(r=>r.target===third));
        check("unbound_discovery_expired",closed.error_code);
      }
      if(at===605){
        const expired=await m.tool("connector_heartbeat",{session_id:sessions[1]});
        assert.equal(expired.error_code,"stale_attachment");
        assert.equal((await m.tool("connector_metrics")).backends.securecrt.sessions,1);
        check("idle_attachment_expired_active_binding_unchanged",expired.error_code);
      }
      save();
    }
    report.sends=tabs.reduce((n,t)=>n+t.Screen.sends.length,0);
    assert.equal(report.sends,2); // One synthetic command and one explicit identity check.
    assert(seconds()>=605 && Date.now()-Date.parse(report.started)>=605000);
    await t.close();
    report.state="completed";
  } catch(e) {
    report.state="failed";
    report.failure_line=e.stack?.match(/lease_wall_clock\.js:(\d+)/)?.[1];
    if(other)await other.close();
    await t.close();
    throw new Error("Wall clock contract failed at line "+report.failure_line);
  } finally {
    report.elapsed_seconds=seconds();report.finished=new Date().toISOString();save();
  }
  console.log("PASS: elapsed lease and retention boundaries", report.elapsed_seconds);
}

if(require.main===module)run(args()).catch(e=>{console.error(e);process.exitCode=1;});
