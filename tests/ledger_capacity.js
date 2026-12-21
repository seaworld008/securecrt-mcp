#!/usr/bin/env node
"use strict";
// Fill a real Engine's operation ledger without terminal or network access.
// Only synthetic loopback commands enter the adapter.
const { MCP, fixture, assert } = require("./node_harness");

async function run(binary) {
  const f=await fixture(binary,{persistent:true});
  let m;
  try {
    m=await new MCP(binary,f.env).start();
    const limits=(await m.tool("connector_doctor")).limits;
    assert.equal(limits.max_operations_per_backend,4096);
    const total=limits.max_operations_per_backend;
    const targets=(await m.tool("connector_list")).securecrt;
    const ids=[];
    for (const row of targets) {
      ids.push((await m.tool("connector_open",{backend:"securecrt",mode:"exec",target:row.target})).session_id);
    }
    const p=i=>({operation_id:"bounded-"+i,command:"printf fixture",session_id:ids[i%2],mode:"posix"});
    const send=i=>m.tool("connector_exec",p(i));
    const retained=new Map();
    for (let i=0;i<total;i+=2) {
      const pair=await Promise.all([send(i),send(i+1)]);
      for(const v of pair) {
        assert.equal(v.exit_code,0);
        assert.equal(v.requires_idle_ack,false);
        retained.set(v.operation_id,v.command_id);
      }
    }
    const metrics=async()=>(await m.tool("connector_metrics")).backends.securecrt;
    const before=await metrics();
    assert.equal(before.operations,total);
    assert.equal(before.commands,limits.max_jobs);
    for (let i=total;i<total+2;i++) {
      const denied=await m.tool("connector_exec",p(i),true);
      assert.equal(denied.error.data.error_code,"capacity_exhausted");
      assert.equal(denied.error.data.sent,false);
    }
    const after=await metrics();
    assert.equal(after.operations,total);
    assert.equal(after.commands,limits.max_jobs,"a rejected operation evicted a valid receipt");
    assert.equal(after.expired_receipts,before.expired_receipts);
    for(let i=total-2;i<total;i++)
      assert.equal((await send(i)).command_id,retained.get(p(i).operation_id));
    const old=(await m.tool("connector_exec",p(0),true)).error.data;
    assert.equal(old.sent,null);
    assert.equal(old.command_id,retained.get(p(0).operation_id));
    assert.equal(old.expiry_reason,"output_cache_capacity");
    assert.equal(f.bridge.sent.length,total);
    assert.equal(f.bridge.interrupts.length,0);
    console.log("PASS: 4096 operation IDs, full ledger preserves live receipts and expired IDs cannot replay");
  } finally {
    if(m) await m.close();
    await f.close();
  }
}
if (require.main===module) run(process.argv[2]).catch(e=>{console.error(e);process.exitCode=1;});
module.exports={run};
