#!/usr/bin/env node
"use strict";
// Real installed JScript, native WSH/COM file I/O and compiled MCP clients.
// Every terminal SDK below is an isolated in-memory double with no network,
// shell evaluation, user profile or credential access.
const fs=require("node:fs"), os=require("node:os"), path=require("node:path");
const {spawn}=require("node:child_process");
const {args,assert,command,hash,MCP,readJSON,sleep}=require("./node_harness");
const {writeJScript}=require("./portable_windows_smoke");
const {resources,stats}=require("./operations_stability");

function driver(backend, number, entry, finished, stop, profile) {
  if (backend==="securecrt") entry=entry.split("\n").slice(2).join("\n");
  const script=String.raw`
var endAt=new Date().getTime()+900000, fsTest=new ActiveXObject("Scripting.FileSystemObject");
var count=0,probes=0,duplicates=0,misroutes=0,seen={},queue=[],rows={},hostIndex=HOST_NUMBER,costTest={};
function pause(ms){
    if(new Date().getTime()>endAt || fsTest.FileExists(STOP_FILE)) throw "isolated test ended";
    WScript.Sleep(ms);
}
function readRows(r,c,last,col) {
    var result=[];
    for(var i=r;i<=last;i++) result.push(String(i==7?"test$ ":(rows[i]||"")).substring(c-1,col));
    return result.join("\r\n")+(last>r?"\r\n":"");
}
function synthetic(text) {
    var start=/MCP_BEGIN_([a-f0-9]{32})/.exec(text);
    var payload=/; eval 'printf wsh-(\d+)-(\d+)';/.exec(text), value;
    if(!start || text.indexOf("MCP_END_"+start[1])<0) {misroutes++;throw "missing marker";}
    if(payload && Number(payload[1])===hostIndex) {
        if(seen[payload[2]]) {duplicates++;throw "repeat";}
        seen[payload[2]]=true;
        count++;
        value="isolated-"+hostIndex+"-"+payload[2];
    } else if(hostIndex<2 && text.indexOf("command uname -n && command id -un")>=0) {
        probes++;value="host-"+hostIndex+"\nfixture";
    } else {misroutes++;throw "unexpected synthetic input";}
    queue=[start[0],value,"MCP_END_"+start[1]+" 0"];
    rows={};rows[4]=queue[0];rows[5]=value;rows[6]=queue[2];
}
var screen={CurrentRow:7,CurrentColumn:7,Rows:7,Columns:100,Synchronous:false,IgnoreEscape:false,
    Get:readRows,Get2:readRows,MatchIndex:0,Send:synthetic,
    ReadString:function(pattern,seconds){this.MatchIndex=queue.length?1:0;return queue.shift()||"";},
    WaitForStrings:function(patterns,ms){
        if(String(patterns[0]).indexOf("MCP_END_")>=0) return 1;
        pause(ms);return 0;
    }
};
var tab={Caption:"same",Index:1,Session:{Connected:true,Config:{GetOption:function(){return "same";}}},Screen:screen};
var crt={Version:"9.6.0",Sleep:pause,GetTabCount:function(){return 1;},GetTab:function(i){if(i!=1)throw "bad index";return tab;}};
var xsh={Session:{Path:"",Sleep:pause,Connected:true,RemotePort:22,UserName:"fixture",SessionName:"same",TabText:"same",
    RemoteAddress:"same",SelectTabName:function(name){return name=="same";}},Screen:screen};
`.replace("HOST_NUMBER",String(number)).replace("STOP_FILE",JSON.stringify(stop));
  const hook="eval(MCP_NATIVE_SOURCE);";
  assert(entry.includes(hook));
  // Optional method timing. No values, paths, requests, IDs or responses
  // leave the fixture. These runs are excluded from latency acceptance.
  const measurement=profile?String.raw`
    function timedTest(name,fn) {
        return function() {
            var t=mcpNow(),key=name;
            if(name=="read" && String(arguments[0]).indexOf("owner.json")>=0) key="readOwner";
            if(name=="write" && String(arguments[1]).indexOf("owner.json")>=0) key="writeOwner";
            try{return fn.apply(this,arguments);}
            finally{
                var row=costTest[key] || (costTest[key]=[0,0,0]),elapsed=mcpNow()-t;
                row[0]++;row[1]+=elapsed;row[2]=Math.max(row[2],elapsed);
            }
        };
    }
    mcpReadUtf8=timedTest("read",mcpReadUtf8);
    if(typeof mcpReadOwner==="function")mcpReadOwner=timedTest("ownerRecord",mcpReadOwner);
    mcpWriteJson=timedTest("write",mcpWriteJson);
    mcpHostRecord=timedTest("host",mcpHostRecord);
    mcpClaimRequest=timedTest("claim",mcpClaimRequest);
    mcpRequestPaths=timedTest("scan",mcpRequestPaths);
    var protoTest=McpWindowsAdapter.prototype;
    protoTest.dispatch=timedTest("dispatch",protoTest.dispatch);
    protoTest.maintain=timedTest("maintain",protoTest.maintain);
    protoTest.yieldHost=timedTest("yield",protoTest.yieldHost);
  `:"";
  return script+entry.replace(hook,hook+measurement+
    'mcpNotifyStarted=function(){};mcpNotify=function(f,d,msg,style){if(style==16)WScript.Quit(9);};')+
    (backend==="xshell"?"\nMain();":"")+
    "\nvar fileTest=fsTest.CreateTextFile("+JSON.stringify(finished)+',false,false);'+
    'fileTest.WriteLine([count,probes,misroutes,duplicates].join(","));'+
    'for(var k in costTest)fileTest.WriteLine(k+","+costTest[k].join(","));fileTest.Close();\n';
}

async function run(o) {
  assert(process.platform==="win32" && o.confirmed_isolated==="true");
  const rounds=Number(o.rounds||625);
  assert(Number.isInteger(rounds) && rounds>=1 && rounds<=1000);
  assert(o.serial===undefined || o.serial==="true" || o.serial==="false");
  const binary=path.resolve(o._[0]),out=path.resolve(o.output);
  const report={scope:"four WSH hosts, installed JScript and two MCP clients, synthetic SDKs, no SSH",
    profile:o.profile==="true"?[]:null,serial:o.serial==="true",
    binary_sha256:hash(binary),state:"starting",started:new Date().toISOString(),rounds,
    requests:0,sends:0,probes:0,failures:0,duplicates:0,misroutes:0,stopped:0,samples:[]};
  fs.writeFileSync(out,JSON.stringify(report),{flag:"wx"});
  const root=fs.mkdtempSync(path.join(os.tmpdir(),"mcp-wsh-load-"));
  const home=path.join(root,"isolated");
  const env={...process.env,USERPROFILE:root,SECURECRT_MCP_HOME:home,CODEX_HOME:path.join(root,"codex")};
  for(const k of Object.keys(env))if(/^SECURECRT_MCP_/i.test(k) && k!=="SECURECRT_MCP_HOME")delete env[k];
  const hosts=[],clients=[],latency={};
  const stop=path.join(root,"stop");
  const save=()=>fs.writeFileSync(out,JSON.stringify(report,null,2)+"\n");
  async function start(backend,i) {
    const entry=path.join(home,backend==="securecrt"?"":"xshell-scripts","mcp-"+backend+".js");
    const file=path.join(root,i+".js"),finished=path.join(root,i+".counts");
    writeJScript(file,driver(backend,i,fs.readFileSync(entry,"utf8"),finished,stop,!!report.profile));
    const machine=(i%2===0)?"System32":"SysWOW64";
    const cscript=path.join(process.env.SystemRoot,machine,"cscript.exe");
    const child=spawn(cscript,["//nologo","//E:JScript",file],{env,windowsHide:true,stdio:"ignore"});
    const h={backend,i,child,finished,bindings:[],closed:new Promise(resolve=>child.once("close",resolve))};
    hosts.push(h);
    const dir=path.join(home,backend+"-native-ipc","instances"),deadline=Date.now()+40000;
    while(Date.now()<deadline) {
      assert.equal(child.exitCode,null,"JScript fixture exited early");
      if(fs.existsSync(dir))for(const id of fs.readdirSync(dir)) {
        try {
          const row=readJSON(path.join(dir,id,"ready.json"));
          if(row.bridge_instance===id && row.host_pid===child.pid) {
            h.id=id;h.dir=path.join(dir,id);
            assert.equal(row.backend,backend);
            report.adapter_sha256??=row.adapter_sha256;
            assert.equal(report.adapter_sha256,row.adapter_sha256);
            return;
          }
        } catch(e) { if(!["ENOENT","EPERM","EACCES"].includes(e.code))throw e; }
      }
      await sleep(50);
    }
    throw Error("no registration");
  }
  async function call(i,op,name,p) {
    report.requests++;
    const t=performance.now(),v=await clients[i].tool(name,p);
    if(op)(latency[op]??=[]).push(+(performance.now()-t).toFixed(3));
    return v;
  }
  async function settled(promises) {
    const all=await Promise.allSettled(promises);
    const failed=all.find(r=>r.status==="rejected");
    if(failed)throw failed.reason;
  }
  let began;
  async function sample(round) {
    const procs=await Promise.all(clients.map(async c=>{
      const v=(await c.tool("connector_metrics")).backends;
      assert.equal(v.securecrt.active+v.xshell.active+v.securecrt.requires_idle_ack+v.xshell.requires_idle_ack+c.pending.size,0);
      return {...await resources(c.process.pid,home),ledger:v.securecrt.operations+v.xshell.operations,
        jobs:v.securecrt.commands+v.xshell.commands};
    }));
    const pending=hosts.reduce((n,h)=>n+fs.readdirSync(h.dir).filter(s=>/\.(request|response)\.json$/.test(s)).length,0);
    assert.equal(pending,0);
    assert.equal(procs[0].ledger+procs[1].ledger,report.sends+report.probes);
    report.samples.push({round,seconds:+((performance.now()-began)/1000).toFixed(3),pending,procs});
    report.latency_ms=Object.fromEntries(Object.entries(latency).map(([k,v])=>[k,stats(v)]));
    save();
  }
  try {
    const setup=await command(binary,["install"],env);
    assert.equal(setup.code,0);
    report.phase="start";
    await settled(["securecrt","securecrt","xshell","xshell"].map(start));
    hosts.sort((a,b)=>a.i-b.i);
    for(let i=0;i<2;i++) {
      clients.push(await new MCP(binary,env).start());
      const list=await call(i,null,"connector_list");
      for(const h of hosts) {
        const tab=list[h.backend].find(t=>t.target.startsWith(h.id+"/"));
        assert(tab);
        h.target=tab.target;
        const binding=await call(i,null,"connector_open",{target:h.target,backend:h.backend,mode:"exec"});
        assert(binding.session_id);
        h.bindings.push(binding.session_id);
      }
    }
    report.phase="guard";
    for (const h of hosts.slice(0,2)) {
      const i=(1+h.i)%2,session_id=h.bindings[i];
      const view=await call(i,null,"connector_read_screen",{session_id,context_only:true});
      assert.equal(view.current_line,"test$");
      const identity={host:"host-"+h.i,user:"fixture",environment:"lab",environment_source:"operator_confirmed"};
      const probe=await call(i,null,"connector_verify_target",{session_id,operation_id:"proof-"+h.i,
        expected:identity,authorize_probe:true,confirmed_idle:true,screen_token:view.screen_token});
      assert.equal(probe.verification?.eligible,true,probe.error_code);
      h.guard={verification_id:probe.command_id,identity};
      report.probes++;
    }
    report.phase="load";report.state="running";
    const fixed=report.requests;
    began=performance.now();
    await sample(0);
    for(let n=1;n<=rounds;n++) {
      const work=clients.map((_,i)=>async()=>{
        const list=await call(i,"list","connector_list");
        for(const h of hosts)assert(list[h.backend].some(r=>r.target===h.target));
      });
      for(const h of hosts)work.push(async()=>{
        const i=(n+h.i)%2,session_id=h.bindings[i];
        const hb=await call(i,h.backend+"_reuse","connector_heartbeat",{session_id});
        assert.equal(hb.session,h.target);
        const operation_id="wsh-"+h.i+"-"+n;
        const p={session_id,command:"printf "+operation_id,mode:"posix",operation_id,timeout_ms:10000};
        if(h.guard && n===1)p.expected_target=h.guard;
        const r=await call(i,h.backend+"_exec","connector_exec",p);
        assert.equal(r.state,"completed",r.error_code);
        assert(r.sent && !r.requires_idle_ack && r.exit_code===0);
        assert.equal(r.text,"isolated-"+h.i+"-"+n+"\n");
        report.sends++;
        const prior=await call(i,"duplicate","connector_exec",p);
        assert.equal(prior.command_id,r.command_id);
        const status=await call(i,"status","connector_get_status",{operation_id,backend:h.backend});
        assert.equal(status.command_id,r.command_id);
      });
      // Keep all four hosts and both clients alive in the serial control.
      // Only the overlap between independent client actions changes.
      if(report.serial) {
        for(const action of work)await action();
      } else await settled(work.map(action=>action()));
      if(n%125===0||n===rounds)await sample(n);
    }
    report.elapsed_seconds=+((performance.now()-began)/1000).toFixed(3);
    report.measured_requests=report.requests-fixed;
    report.requests_per_second=+(report.measured_requests/report.elapsed_seconds).toFixed(2);
    report.phase="normal-stop";
    for(const h of hosts) {
      const r=await command(binary,["stop-native-host","--backend",h.backend,"--instance",h.id,"--confirmed-idle"],env);
      assert.equal(r.code,0);
      assert.equal(await h.closed,0);
      const [counts,...lines]=fs.readFileSync(h.finished,"ascii").trim().split(/\r?\n/);
      const [sent,probes,misroutes,duplicates]=counts.split(",").map(Number);
      if(report.profile) {
        const times={};
        for(const line of lines) {
          const [key,...values]=line.split(",");
          assert(["read","readOwner","ownerRecord","write","writeOwner","host","claim","scan","dispatch","maintain","yield"].includes(key));
          const [calls,total,max]=values.map(Number);
          times[key]={calls,total,max,mean:+(total/calls).toFixed(2)};
        }
        assert(times.dispatch && times.read);
        report.profile.push({backend:h.backend,times});
      }
      report.misroutes+=misroutes;report.duplicates+=duplicates;
      assert.equal(sent,rounds);
      assert.equal(probes,h.i<2?1:0);
      report.stopped++;
    }
    assert.equal(report.misroutes+report.duplicates,0);
    report.state="completed";
  } catch(e) {
    report.failure_line=e.stack?.match(/windows_host_load\.js:(\d+)/)?.[1];
    report.failures++;report.state="failed";
    console.error("Isolated WSH failure, kept local evidence:",root);
    process.exitCode=1;
  } finally {
    for (const c of clients)await c.close();
    if(hosts.some(h=>h.child.exitCode===null))fs.writeFileSync(stop,"",{flag:"wx"});
    await Promise.all(hosts.map(h=>h.closed));
    report.finished=new Date().toISOString();
    save();
    if(report.state==="completed" && path.dirname(fs.realpathSync(root))===fs.realpathSync(os.tmpdir()) &&
      path.basename(root).startsWith("mcp-wsh-load-"))fs.rmSync(root,{recursive:true,maxRetries:4,retryDelay:100});
  }
  console.log("WSH synthetic SDK:",report.state,report.phase,report.requests,report.sends);
}
if(require.main===module)run(args()).catch(()=>{console.error("WSH fixture could not complete");process.exitCode=1;});
