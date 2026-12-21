#!/usr/bin/env node
"use strict";
// Two retained clients and four independent file-IPC adapters. These are
// local transport fixtures, not SDK, network, or desktop performance numbers.
const fs=require("node:fs"),path=require("node:path"),os=require("node:os");
const {MCP,command,hash,args,assert,readJSON,writeJSON,sleep}=require("./node_harness");
const {FileAdapter}=require("./file_transport_fault_smoke");
const {resources,stats}=require("./operations_stability");

async function run(binary,options) {
  const seconds=Number(options.seconds || 0);
  // Preserve the original continuously republished stress case by default.
  // The optional one-second cadence matches the production registration rate.
  const heartbeatMs=Number(options.heartbeat_ms || 0);
  assert([0,1000].includes(heartbeatMs));
  assert(Number.isSafeInteger(seconds) && seconds>=0 && seconds<=72*3600);
  assert(!seconds || !options.rounds,"choose either duration or fast rounds");
  const rounds=seconds ? Math.ceil(seconds/90) : Number(options.rounds || 625), output=path.resolve(options.output);
  assert(Number.isSafeInteger(rounds) && rounds>0 && rounds<=3000);
  const report={scope:"two compiled Engines, SecureCRT and Xshell, four local file IPC doubles",
    binary_sha256:hash(binary),rounds,requested_seconds:seconds,completed_rounds:0,heartbeat_ms:heartbeatMs,
    injected_heartbeat_gaps:0,recovered:0,requests:0,failures:0,misroutes:0,duplicates:0,
    sends:0,state:"starting",samples:[],started:new Date().toISOString()};
  fs.writeFileSync(output,JSON.stringify(report),{flag:"wx"});
  const home=fs.mkdtempSync(path.join(os.tmpdir(),"securecrt-ipc-load-"));
  const env={...process.env,SECURECRT_MCP_HOME:home,CODEX_HOME:path.join(home,"codex")};
  const hosts=[],clients=[],seen=new Set(),durations={};
  let began;
  const elapsed=()=>+((performance.now()-began)/1000).toFixed(3);
  const write=()=>{
    report.elapsed_seconds=elapsed();
    report.requests_per_second=+(report.requests/Math.max(report.elapsed_seconds,0.001)).toFixed(2);
    report.latency_ms=Object.fromEntries(Object.entries(durations).map(([k,v])=>[k,stats(v)]));
    fs.writeFileSync(output,JSON.stringify(report,null,2)+"\n");
  };
  async function call(i,key,tool,params) {
    const start=performance.now();
    report.requests++;
    const value=await clients[i].tool(tool,params);
    (durations[key]??=[]).push(+(performance.now()-start).toFixed(3));
    return value;
  }
  async function snapshot(round) {
    const processes=await Promise.all(clients.map(async m=>{
      const v=(await m.tool("connector_metrics")).backends;
      const sample={...await resources(m.process.pid,home),pending:m.pending.size,
        jobs:v.securecrt.commands+v.xshell.commands,ledger:v.securecrt.operations+v.xshell.operations,
        active:v.securecrt.active+v.xshell.active,outstanding:v.securecrt.requires_idle_ack+v.xshell.requires_idle_ack};
      assert.equal(sample.pending+sample.active+sample.outstanding,0);
      assert(sample.jobs<=64);
      return sample;
    }));
    let ipc_files=0;
    for(const h of hosts) {
      assert(!h.w.error && !h.w.fake.active.size && !h.w.fake.interrupts.length);
      ipc_files+=fs.readdirSync(h.w.directory).filter(n=>/\.(?:request|response)\.json$|\.request\.tmp$/.test(n)).length;
    }
    report.samples.push({round,seconds:elapsed(),ipc_files,processes});
    assert.equal(ipc_files,0);
    assert.equal(processes[0].ledger+processes[1].ledger,seen.size);
    assert.equal(report.sends,seen.size);
    write();
  }
  async function gap(index) {
    // Make one synthetic registration stale while the other three stay
    // live. Only a read is issued during the outage. No input is retried.
    const h=hosts[index%hosts.length], w=h.w;
    w.blockedUntil=Infinity;
    const ready=path.join(w.directory,"ready.json"), prior=readJSON(ready);
    writeJSON(ready,{...prior,last_poll_ms:Date.now()-20000});
    report.injected_heartbeat_gaps++;
    const listed=await call(0,"list_during_gap","connector_list");
    for (const peer of hosts)
      assert.equal(listed[peer.backend].some(row=>row.target===peer.target),peer!==h);
    w.blockedUntil=0;w.publish();
    const restored=await call(0,"heartbeat_after_gap","connector_heartbeat",{session_id:h.handles[0]});
    assert.equal(restored.session,h.target);
    report.recovered++;
  }
  try {
    assert.equal((await command(binary,["init"],env)).code,0);
    for(const backend of ["securecrt","xshell"]) {
      const config=path.join(home,backend==="securecrt"?"bridge.json":"xshell_bridge.json");
      const secret=readJSON(fs.existsSync(config)?config:path.join(home,"bridge.json"));
      secret.ipc_dir=path.join(home,backend+"-ipc");
      writeJSON(config,secret);
      for(let n=0;n<2;n++){
        const w=new FileAdapter(secret.ipc_dir,secret.token);
        w.registrationInterval=heartbeatMs;
        const target=w.instance+"/session/1", idx=hosts.length;
        hosts.push({w,target,idx,backend,handles:[]});
        const original=w.fake.method.bind(w.fake);
        w.fake.method=async(method,p)=>{
          if(method==="prepare_and_begin" || method==="begin"){
            const marker=p.text.match(/ipcjob-(\d+)-(\d+)/);
            if(!marker || Number(marker[1])!==idx || p.session!==target || w.fake.bindings.get(p.attachment_id)!==target){
              report.misroutes++;throw Error("wrong binding");
            }
            if(seen.has(marker[0])) {report.duplicates++;throw Error("duplicate");}
            seen.add(marker[0]);report.sends++;
          }
          const result=await original(method,p);
          if(method==="poll_bulk")result.text=result.text.replace("hello","answer-"+idx);
          return result;
        };
      }
    }
    began=performance.now();report.state="running";
    for(let i=0;i<2;i++){
      clients.push(await new MCP(binary,env).start());
      for(const h of hosts){
        const value=await call(i,"bind","connector_open",{backend:h.backend,mode:"exec",target:h.target});
        assert(value.session_id);h.handles[i]=value.session_id;
      }
    }
    await snapshot(0);
    for(let n=1;n<=rounds && (!seconds || elapsed()<seconds);n++){
      if(seconds) {
        for(const h of hosts) h.w.pollEvery(2);
        if((n-1)%10===0) await gap((n-1)/10);
      }
      const work=clients.map(async(_,i)=>{
        const list=await call(i,"list","connector_list");
        for(const h of hosts)assert(list[h.backend].some(r=>r.target===h.target));
      });
      for(const h of hosts)work.push((async()=>{
        const i=(n+h.idx)%2,session_id=h.handles[i];
        const heartbeat=await call(i,h.backend+"_reuse","connector_heartbeat",{session_id});
        assert.equal(heartbeat.session,h.target);
        const operation_id="ipcjob-"+h.idx+"-"+n;
        const p={session_id,command:"printf "+operation_id,operation_id,mode:"posix",timeout_ms:10000};
        const receipt=await call(i,h.backend+"_exec","connector_exec",p);
        assert.equal(receipt.state,"completed");
        assert.equal(receipt.sent,true);assert.equal(receipt.exit_code,0);
        assert.equal(receipt.text,"answer-"+h.idx+"\n");
        const [again,status]=await Promise.all([
          call(i,"duplicate","connector_exec",p),
          call(i,"status","connector_get_status",{operation_id,backend:h.backend})]);
        assert.equal(again.command_id,receipt.command_id);
        assert.equal(status.command_id,receipt.command_id);
      })());
      const results=await Promise.allSettled(work);
      const errors=results.filter(r=>r.status==="rejected");
      if(errors.length){report.failures+=errors.length;throw errors[0].reason;}
      assert.equal(report.sends,n*hosts.length);
      report.completed_rounds=n;
      if(seconds) {
        // Publish a low-frequency idle heartbeat without hammering local
        // storage for hours. Keep every Engine and original binding alive.
        for(const h of hosts) h.w.pollEvery(1500);
        if(n%4===1) await snapshot(n);
        await sleep(Math.max(0,Math.min(90000,(seconds-elapsed())*1000)));
      } else if(n%125===0 || n===rounds) await snapshot(n);
    }
    if(seconds) {
      while(elapsed()<seconds) await sleep(Math.max(1,(seconds-elapsed())*1000));
      await snapshot(report.completed_rounds);
      assert.equal(report.injected_heartbeat_gaps, report.recovered);
    }
    assert.equal(hosts.reduce((s,h)=>s+h.w.fake.sent.length,0),report.sends);
    report.state="completed";
  } catch(e) {
    report.failures ||= 1;
    report.state="failed";
    report.failure_line=e.stack?.match(/file_ipc_stability\.js:(\d+)/)?.[1];
    throw new Error("File IPC stress failed at line "+report.failure_line);
  } finally {
    for(const m of clients)await m.close();
    for(const h of hosts)h.w.close();
    report.finished=new Date().toISOString();
    write();
    if(report.state==="completed" && path.dirname(fs.realpathSync(home))===fs.realpathSync(os.tmpdir()) &&
      path.basename(home).startsWith("securecrt-ipc-load-"))fs.rmSync(home,{recursive:true,force:true});
  }
  console.log("PASS: isolated file IPC load",report.requests,"requests",report.sends,"sends",report.elapsed_seconds,"seconds");
}
if(require.main===module){
  const o=args();run(o._[0],o).catch(e=>{console.error(e);process.exitCode=1;});
}
