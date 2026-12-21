#!/usr/bin/env node
"use strict";
// Compiled MCP and a local wire double. No SDK, remote shell or terminal input.
const fs=require("node:fs"), path=require("node:path");
const {MCP,fixture,sleep,assert}=require("./node_harness");
async function until(check,ms=2500) {
  const deadline=Date.now()+ms;
  while(Date.now()<deadline) {
    const value=await check();
    if(value)return value;
    await sleep(10);
  }
  throw Error("Expected local fixture transition did not occur");
}
async function run(binary) {
  const f=await fixture(binary,{persistent:true});
  const file=path.join(f.home,"config.toml");
  fs.writeFileSync(file,fs.readFileSync(file,"utf8").replace("request_timeout_ms = 5000","request_timeout_ms = 2000"));
  const m=await new MCP(binary,f.env).start();
  const sessions=[],original=f.bridge.method.bind(f.bridge);
  const status=operation_id=>m.tool("connector_get_status",{operation_id});
  const submit=(operation_id,n=0)=>({session_id:sessions[n],operation_id,command:"printf fixed",mode:"posix",timeout_ms:3000});
  const begin=operation_id=>{
    const id=++m.index;
    m.send({jsonrpc:"2.0",id,method:"tools/call",params:{name:"connector_exec",arguments:submit(operation_id)}});
    return ()=>m.send({jsonrpc:"2.0",method:"notifications/cancelled",params:{requestId:id}});
  };
  try {
    for(const row of (await m.tool("connector_list")).securecrt)
      sessions.push((await m.tool("connector_open",{backend:"securecrt",target:row.target,mode:"exec"})).session_id);
    // Hold the command lane with a read. Cancel a waiting submit before
    // its first byte can be published. Never send it when the lane clears.
    let held=false, release;
    const barrier=new Promise(resolve=>{release=resolve;});
    f.bridge.method=async(method,p)=>{
      if(method==="heartbeat"){held=true;await barrier;}
      return original(method,p);
    };
    const heartbeat=m.tool("connector_heartbeat",{session_id:sessions[1]});
    await until(()=>held);
    const cancel=begin("queued");
    const queued=await until(async()=>{const v=await status("queued");return v.state==="starting" && v;});
    assert.equal(queued.sent,null);
    cancel();
    await sleep(150);
    release();
    await heartbeat;
    const before=await m.done(queued.command_id,3000);
    assert.equal(before.sent,false);assert.equal(before.state,"rejected");
    assert(!before.requires_idle_ack);
    assert.equal(f.bridge.sent.length,0);
    assert.equal((await m.tool("connector_exec",submit("queued"))).command_id,queued.command_id);
    assert.equal(f.bridge.sent.length,0);
    // Cancellation after a possible publication keeps a durable in-Engine
    // interlock. Do not convert it to a preflight failure or cancel the shell.
    let unblock;
    const sentBarrier=new Promise(resolve=>{unblock=resolve;});
    f.bridge.method=async(method,p)=>{
      const value=await original(method,p);
      if(method==="prepare_and_begin")await sentBarrier;
      return value;
    };
    const cancelAfter=begin("published");
    await until(()=>f.bridge.sent.length===1);
    cancelAfter();
    const uncertain=await until(async()=>{const v=await status("published");return v.state==="unknown" && v;},1200);
    unblock();
    assert.equal(uncertain.sent,null);
    assert.equal(uncertain.requires_idle_ack,true);
    assert.equal((await m.tool("connector_exec",submit("published"))).command_id,uncertain.command_id);
    assert.equal((await m.tool("connector_exec",submit("blocked"))).sent,false);
    assert.equal(f.bridge.sent.length,1);
    f.bridge.method=async(method,p)=>{
      const value=await original(method,p);
      if(method==="prepare_and_begin")await sleep(2200);
      return value;
    };
    const expired=await m.tool("connector_exec",submit("reply-timeout",1));
    assert.equal(expired.error_code,"dispatch_timeout_unknown");
    assert.equal(expired.sent,null);assert(expired.requires_idle_ack);
    await sleep(300);
    assert.equal((await status("reply-timeout")).command_id,expired.command_id);
    assert.equal(f.bridge.sent.length,2);assert.equal(f.bridge.interrupts.length,0);
    console.log("PASS: legacy cancellation before publication, after send, delayed response and timeout preserve the correct ledger and no replay");
  } finally {await m.close();await f.close();}
}
if(require.main===module)run(process.argv[2]).catch(e=>{console.error(e);process.exitCode=1;});
module.exports={run};
