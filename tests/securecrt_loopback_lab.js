#!/usr/bin/env node
"use strict";
// Opt-in live Windows UI lab. The generated script is NOT an installed entry.
// The matching adapter runs in a new /F profile, with its native Tab objects.
// The responder accepts only the hardcoded test envelopes; no input is evaluated.
const fs = require("node:fs"), os = require("node:os"), path = require("node:path");
const crypto = require("node:crypto"), net = require("node:net");
const { spawn } = require("node:child_process");
const { assert, args, command, hash, MCP, readJSON, sleep, ROOT } = require("./node_harness");
const { writeJScript } = require("./portable_windows_smoke");
const { stats,resources } = require("./operations_stability");

const fixed = ["printf lab-short", "sleep 0.2; printf lab-delay", "printf lab-lines", "printf lab-stale"];
const rows = Array.from({length:2500}, (_, i) => "行" + String(i+1).padStart(4,"0")+"-中文");
function envelope(cmd, key) {
  return "printf '\\n%s\\n' 'MCP_BEGIN_" + key + "'; eval '" + cmd + "'; printf '\\nMCP_END_" + key + " %s\\n' \"$?\"";
}

function driver(entry, folder, port, profileTiming) {
  const wrapper = String.raw`
function labHost(real) {
    var folder=FOLDER, port=PORT, fso=new ActiveXObject("Scripting.FileSystemObject");
    var owned=[], phase=0, failed=false, initial=real.GetTabCount();
    function file(name) { return fso.BuildPath(folder,name); }
    function flag(name) { return fso.FileExists(file(name)); }
    function mark(name) { var f=fso.CreateTextFile(file(name),false,false);f.Close(); }
    function checked(i) {
        var t=real.GetTab(i);
        if(!t.Session.Connected) return t;
        for(var j=0;j<owned.length;j++) if(owned[j] && owned[j].Session.Connected && owned[j].Index==i) return t;
        throw "Unexpected tab in isolated fixture";
    }
    function add() {
        var t=real.Session.ConnectInTab("/RAW 127.0.0.1 "+port,true,true);
        if(!t || !t.Session.Connected) throw "Local fixture connection failed";
        owned.push(t);
        t.Caption="Isolated MCP Lab";
    }
    function close(i) {
        var tab=owned[i];
        if(!tab) return;
        if(tab.Session.Connected) tab.Session.Disconnect();
        try { tab.Close(); } catch(alreadyClosed) {
            try { if(tab.Session.Connected) throw "Still connected"; }
            catch(invalidRef) { if(String(invalidRef)=="Still connected") throw invalidRef; }
        }
        owned[i]=null;
    }
    for(var i=1;i<=initial;i++) if(real.GetTab(i).Session.Connected) throw "Expected a new empty profile";
    function step() {
        if(failed || !flag("do-"+(phase+1))) return;
        phase++;
        try {
            if(phase==1 || phase==2 || phase==4) {add();add();}
            else if(phase==3) {owned[3].Activate();close(2);close(1);}
            else if(phase==5) {owned[0].Activate();}
            else throw "Invalid lab phase";
            real.Sleep(150);
            mark("done-"+phase);
        } catch(e) { failed=true;mark("failed-"+phase+"-"+Number(e.number || 0)); }
    }
    return {Version:real.Version,GetTabCount:function(){
            if(flag("delay-list") && !flag("list-delayed")) {
                mark("list-delayed");
                real.Sleep(1800);
            }
            return real.GetTabCount();
        },
        GetTab:checked, Sleep:function(ms){ real.Sleep(ms); step(); },
        finish:function(){
            if(!flag("finish")) return;
            // Closing the last tab can unload the script before it records
            // completion. Disconnect owned peers, then close the empty process.
            mark("leaving");
            for(var j=owned.length-1;j>=0;j--) if(owned[j]) {
                if(owned[j].Session.Connected) owned[j].Session.Disconnect();
                mark("disconnected-"+j);
            }
            real.Sleep(150);
            for(j=1;j<=real.GetTabCount();j++) if(real.GetTab(j).Session.Connected) return;
            mark("finished");
            real.Quit();
        }};
}
`.replace("FOLDER", JSON.stringify(folder)).replace("PORT", String(port));
  const hook = "var host = MCP_BACKEND == \"xshell\" ? xsh : crt;";
  const run = "mcpServeWindows(host, MCP_BACKEND, config, MCP_NATIVE_SOURCE);";
  assert(entry.includes(hook) && entry.includes(run));
  // Optional fixture-only profiling wraps methods without collecting any
  // arguments or output. Never use those runs as latency acceptance evidence.
  let invoke = run;
  if(profileTiming) {
    const profiling = String.raw`
    var cost={}, proto=McpWindowsAdapter.prototype, prevReply=0;
    function recordMs(name,dt) {
        var k=cost[name] || (cost[name]={count:0,total:0,max:0});
        k.count++;k.total+=dt;k.max=Math.max(k.max,dt);
    }
    function measure(name,fn) {
        return function() {
            var t=mcpNow();
            if(name=="dispatch" && (arguments[0]=="prepare_and_begin" || arguments[0]=="end")) {
                recordMs("queue_"+arguments[0],t-(this.deadline-5000));
                if(prevReply) recordMs("gap_"+arguments[0],t-prevReply);
                if(arguments[0]=="end") {
                    var current=this.captures[arguments[1].capture_id];
                    if(current) {
                       recordMs("sync_count",current.oldSync===true?1:0);
                       recordMs("sync_enabled",current.oldSync?1:0);
                       recordMs("numeric_zero",current.oldSync===0?1:0);
                       recordMs("marker_count",current.completionObserved?1:0);
                    }
                }
            }
            try { return fn.apply(this,arguments); }
            finally {
                if(name=="writeJson" && String(arguments[1]).indexOf(".response.json")>=0) prevReply=mcpNow();
                recordMs(name,mcpNow()-t);
            }
        };
    }
    var names=["yieldHost","begin","refreshTab","session","input","context","end","pumpPrompt","poll","maintain","metadata","dispatch"];
    for(var ix=0;ix<names.length;ix++) proto[names[ix]]=measure(names[ix], proto[names[ix]]);
    mcpReadUtf8=measure("readUtf8",mcpReadUtf8);
    mcpHostRecord=measure("writeFence",mcpHostRecord);
    mcpWriteJson=measure("writeJson",mcpWriteJson);
    mcpClaimRequest=measure("claim",mcpClaimRequest);
    mcpRequestPaths=measure("requestPaths",mcpRequestPaths);
`;
    invoke=profiling + "\n" + run + "\nmcpWriteJson(fso,"+
      JSON.stringify(path.join(folder,"timing.json"))+",cost);";
  }
  return entry.replace("var MCP_STARTED = false;", () => wrapper + "\nvar MCP_STARTED = false;")
    .replace(hook, "var host=labHost(crt);")
    .replace(run, () => invoke + "\nhost.finish();");
}

async function until(check, limit, description) {
  const deadline=Date.now()+limit;
  while (Date.now() < deadline) {
    const value = check();
    if (value) return value;
    await sleep(60);
  }
  throw new Error(description);
}

async function run(options) {
  assert.equal(process.platform,"win32");
  assert.equal(options.confirmed_isolated,"true","explicit authorization for a new isolated GUI profile is required");
  assert(["startup","tabs","processes","stability"].includes(options.scenario));
  const duration=Number(options.seconds);
  if(options.scenario==="stability")assert(Number.isInteger(duration) && duration>=30 && duration<=72*3600);
  const binary=path.resolve(options._[0]), exe=options.executable;
  assert(path.isAbsolute(exe) && path.basename(exe).toLowerCase()==="securecrt.exe" && fs.statSync(exe).isFile());
  assert.equal(hash(exe),options.executable_sha256,"explicitly selected terminal image changed");
  const output=path.resolve(options.output);
  const root=fs.mkdtempSync(path.join(os.tmpdir(),"securecrt-loopback-"));
  const app=path.join(root,"app"), launcher=path.join(app,"mcp-securecrt.js");
  const env={...process.env,SECURECRT_MCP_HOME:app,CODEX_HOME:path.join(root,"codex")};
  for(const key of ["SECURECRT_MCP_SHORTCUTS","SECURECRT_MCP_XSHELL_SCRIPTS","SECURECRT_MCP_SECURECRT_SCRIPTS",
    "SECURECRT_MCP_SECURECRT_EXE","SECURECRT_MCP_XSHELL_EXE"]) delete env[key];
  const report={scope:"new SecureCRT /F UI, real native tabs and adapter, synthetic RAW loopback, no SSH",
    scenario:options.scenario,started:new Date().toISOString(),binary_sha256:hash(binary),
    adapter_sha256:hash(path.join(ROOT,"bridge/windows_bridge.js")),state:"running",
    phase:"prepare",processes:0,connections:0,sends:0,duplicates:0,unexpected:0,misroutes:0,
    refused_stale:0,launch_ms:[],checkpoints:[],stopped:0,exited:0};
  fs.writeFileSync(output,JSON.stringify(report),{flag:"wx"});
  const save=()=>fs.writeFileSync(output,JSON.stringify(report,null,2)+"\n");
  const checkpoint=phase=>{report.phase=phase;save();};
  const hosts=[], peers=[], markers=new Set(), expectations=new Map();
  const samples={before_responder:[],responder:[],after_responder:[],audit:[],first_output:[],end_after_output:[]};
  let m, uncertain=false, opening=null;
  const prompt=crypto.randomBytes(6).toString("hex");
  const server=net.createServer(socket=>{
    if(!opening) {report.unexpected++;socket.destroy();return;}
    const peer={socket,index:++report.connections,buffer:"",busy:false,host:opening};
    peers.push(peer);
    socket.setNoDelay(true);
    socket.on("error",()=>{});
    socket.on("data",chunk=>{
      peer.buffer+=chunk.toString("ascii");
      if (peer.buffer.length>8192) {report.unexpected++;socket.destroy();return;}
      const end=peer.buffer.search(/[\r\n]/);
      if(end<0)return;
      const line=peer.buffer.slice(0,end);
      peer.buffer=peer.buffer.slice(end).replace(/^[\r\n]+/,"");
      if(!line)return;
      report.sends++;
      const key=line.match(/MCP_BEGIN_([a-f0-9]{32})/)?.[1];
      const cmd=key && fixed.find(c=>envelope(c,key)===line);
      if(!cmd || peer.busy || peer.buffer) { report.unexpected++;return; }
      if(markers.has(key)) {report.duplicates++;return;}
      markers.add(key);
      const wanted=expectations.get(peer.index);
      if(!wanted || wanted.cmd!==cmd) {report.misroutes++;return;}
      wanted.received=performance.now();
      expectations.delete(peer.index);
      peer.busy=true;
      const body=cmd===fixed[2]?rows.join("\r\n"):"reply-"+peer.index;
      const reply=()=>{
        socket.write("\r\nMCP_BEGIN_"+key+"\r\n"+body+"\r\nMCP_END_"+key+" 0\r\n"+peer.prompt+" ");
        wanted.replied=performance.now();
        peer.busy=false;
      };
      if(cmd===fixed[1])setTimeout(reply,200);else reply();
    });
    peer.prompt=prompt+"-"+peer.index+"$";
    socket.write("\r\n"+peer.prompt+" ");
  });
  const ipc=path.join(app,"securecrt-native-ipc","instances");
  async function start() {
    checkpoint("launch-"+hosts.length);
    const work=path.join(root,"process-"+hosts.length), profile=path.join(work,"profile");
    fs.mkdirSync(work);fs.mkdirSync(profile);
    const script=path.join(work,"fixture.js");
    writeJScript(script,driver(fs.readFileSync(launcher,"utf8"),work,server.address().port,options.profile_timing==="true"));
    const t=performance.now();
    const child=spawn(exe,["/F",profile,"/SCRIPT",script],{cwd:path.dirname(exe),stdio:"ignore",env,windowsHide:true});
    const h={child,work,phase:0,stopped:false};
    hosts.push(h);
    child.unref();
    const registration=await until(()=>{
      if(child.exitCode!==null)throw new Error("fixture process exited");
      if(fs.existsSync(path.join(app,"securecrt-startup-error.json")))throw new Error("fixture startup error");
      if(!fs.existsSync(ipc))return;
      for(const name of fs.readdirSync(ipc)){
        try {
          const r=readJSON(path.join(ipc,name,"ready.json"));
          if(r.host_pid===child.pid && r.bridge_instance===name && r.adapter_sha256===report.adapter_sha256 && r.protocol_version===2) return r;
        } catch(e) { if(!["ENOENT","EACCES","EPERM","EBUSY"].includes(e.code))throw e; }
      }
    },35000,"fixture startup was not confirmed");
    h.id=registration.bridge_instance;
    report.launch_ms.push(Math.round(performance.now()-t));
    report.processes++;
    return h;
  }
  async function step(h) {
    const n=++h.phase;
    assert(h.id && h.child.exitCode===null && !uncertain);
    checkpoint("tabs-"+n);
    if([1,2,4].includes(n))opening=h;
    fs.writeFileSync(path.join(h.work,"do-"+n),"",{flag:"wx"});
    await until(()=>{
      const failed=fs.readdirSync(h.work).find(s=>s.startsWith("failed-"));
      if(failed) throw new Error(failed);
      return fs.existsSync(path.join(h.work,"done-"+n));
    },15000,"native tab operation not confirmed");
    opening=null;
  }
  async function list(expected) {
    const list=await m.tool("connector_list");
    assert.equal(list.securecrt.length,expected);
    for(const tab of list.securecrt)assert(hosts.some(h=>!h.stopped && h.id && tab.target.startsWith(h.id+"/")));
    report.checkpoints.push(expected);
    save();
    return list.securecrt;
  }
  async function inspect(row) {
    const view=await m.tool("connector_read_screen",{session_id:row.session_id,context_only:true});
    const peer=peers.find(x=>x.prompt===view.current_line);
    if(!peer || peer.socket.destroyed || peer.busy || view.unresolved || view.active_capture) {
      report.inspect_failure={matched:!!peer,blank:view.current_line==="",
        active:!!view.active_capture,unresolved:!!view.unresolved,error_code:view.error_code};
    }
    assert(peer && !peer.socket.destroyed && !peer.busy && !view.unresolved && !view.active_capture);
    if(row.index)assert.equal(row.index,peer.index);
    row.index=peer.index;
  }
  async function bind(tab) {
    const attached=await m.tool("connector_open",{backend:"securecrt",target:tab.target,mode:"exec"});
    const row={session_id:attached.session_id,target:tab.target};
    await inspect(row);
    return row;
  }
  let seq=0;
  async function concurrent(rows) {
    // A rejected preflight on one tab must not close the client or socket
    // under a sibling that has already submitted an authorized command.
    const settled=await Promise.allSettled(rows.map(row=>send(row)));
    const failure=settled.find(r=>r.status==="rejected");
    if(failure) throw failure.reason;
  }
  async function send(row,cmd=fixed[0],logged=false,measure=false) {
    await inspect(row);
    assert(!expectations.has(row.index));
    const observation={cmd};
    expectations.set(row.index,observation);
    const p={session_id:row.session_id,command:cmd,operation_id:"fixed-"+ ++seq,
      mode:"posix",timeout_ms:10000,wait_ms:10000,prefer_native_log:logged};
    const start=performance.now();
    let result=await m.tool("connector_exec",p);
    if(["starting","running"].includes(result.state)) result=await m.done(result.command_id,5000);
    const end=performance.now();
    const ms=+(end-start).toFixed(2);
    if(measure && result.timing?.first_output_us && observation.replied){
      samples.before_responder.push(+(observation.received-start).toFixed(2));
      samples.responder.push(+(observation.replied-observation.received).toFixed(3));
      samples.after_responder.push(+(end-observation.replied).toFixed(2));
      samples.audit.push(result.timing.audit_dispatch_us/1000);
      samples.first_output.push(result.timing.first_output_us/1000);
      samples.end_after_output.push((result.timing.elapsed_us-result.timing.first_output_us)/1000);
    }
    if(result.sent===false) expectations.delete(row.index);
    if(result.state!=="completed" && result.sent!==false || result.requires_idle_ack) uncertain=true;
    if(result.state!=="completed" || result.exit_code!==0 || result.sent!==true || result.requires_idle_ack){
      report.failure={state:result.state, sent:result.sent, error_code:result.error_code, ms};
      throw new Error("fixture command did not complete");
    }
    assert(!expectations.has(row.index) && !report.duplicates && !report.misroutes && !report.unexpected);
    if(cmd===fixed[2]){
      let cursor=0, text="", pages=0;
      do {
        const page=await m.tool("connector_read",{command_id:result.command_id,cursor,max_bytes:4096});
        assert(!page.gap && !page.truncated);
        text+=page.text;cursor=page.next_cursor;
        assert(++pages<=100);
      } while(cursor!==null);
      const exact=text===rows.join("\n")+"\n";
      (report.long_output??=[]).push({ms,pages,exact,transport:result.capture_transport,
        lines:text.split("\n").length-1,incomplete:result.capture_may_be_incomplete});
      assert(exact && ms<=10000 && !result.capture_may_be_incomplete);
      if(logged)assert.equal(result.capture_transport,"native_raw_log");
    } else assert.equal(result.text,"reply-"+row.index+"\n");
    return ms;
  }
  async function stale(row) {
    const before=report.sends;
    const rejected=await m.tool("connector_exec",{session_id:row.session_id,mode:"posix",command:fixed[3],
      operation_id:"retired-"+ ++seq,timeout_ms:10000});
    assert.equal(rejected.sent,false);
    assert.equal(report.sends,before);
    report.refused_stale++;
  }
  async function stop(h) {
    assert(!uncertain && !expectations.size && h.id && h.child.exitCode===null);
    const live=readJSON(path.join(ipc,h.id,"ready.json"));
    assert.equal(live.host_pid,h.child.pid);
    assert.equal(live.adapter_sha256,report.adapter_sha256);
    fs.writeFileSync(path.join(h.work,"finish"),"",{flag:"wx"});
    h.stopped=true;
    const result=await command(binary,["stop-native-host","--backend","securecrt","--instance",h.id,"--confirmed-idle"],env);
    assert.equal(result.code,0);
    assert.equal(JSON.parse(result.stdout).stopped,true);
    report.stopped++;
    for(const peer of peers)if(peer.host===h && !peer.socket.destroyed)peer.socket.end();
    await until(()=>h.child.exitCode!==null,12000,"fixture did not close normally");
    assert(fs.existsSync(path.join(h.work,"finished")));
    report.exited++;
    if(options.profile_timing==="true")report.fixture_cost_ms=readJSON(path.join(h.work,"timing.json"));
  }
  try {
    await new Promise((resolve,reject)=>{server.once("error",reject);server.listen(0,"127.0.0.1",resolve);});
    const setup=await command(binary,["install"],env);
    assert.equal(setup.code,0);
    const raw=fs.readFileSync(launcher,"utf8");
    const source=JSON.parse(raw.match(/^var MCP_NATIVE_SOURCE = (.+);$/m)[1]);
    report.adapter_sha256=crypto.createHash("sha256").update(source).digest("hex");
    report.matches_worktree=report.adapter_sha256===hash(path.join(ROOT,"bridge/windows_bridge.js"));
    m=await new MCP(binary,env).start();
    const first=await start();
    const hasDoctor=(await m.request("tools/list")).result.tools.some(t=>t.name==="connector_doctor");
    if(hasDoctor) {
      const diagnostic=await m.tool("connector_doctor");
      const matching=diagnostic.backends.securecrt.instances.find(r=>r.host_pid===first.child.pid);
      assert(matching?.source_sha256_match && matching.version_match && matching.strict_target);
    }
    const cliReport=await command(binary,["doctor","--backend","securecrt","--instance",first.id],env);
    const runtime=JSON.parse(cliReport.stdout).instances[0].runtime;
    assert.equal(runtime.adapter_sha256,report.adapter_sha256);
    report.terminal_version=runtime.securecrt_version.match(/[0-9]+(?:\.[0-9]+)+/)?.[0]||null;
    await list(0);
    if(options.scenario==="startup"){
      checkpoint("concurrent-start");
      const operations=Array.from({length:6},(_,i)=>["start","--backend","securecrt","--pid",
        String(first.child.pid),...(i===0?["--executable",exe]:[])]);
      const replies=await Promise.all([...operations,["install"]].map(a=>command(binary,a,env,60000)));
      assert.equal(replies.pop().code,0);
      for(const reply of replies){
        assert.equal(reply.code,0);
        const result=JSON.parse(reply.stdout);
        assert.equal(result.state,"already_running");
        assert.equal(result.remote_input,false);
        assert.deepEqual(result.hosts.map(h=>h.instance),[first.id]);
      }
      report.concurrent_starts=replies.length;
      await list(0);
    }
    if(options.scenario==="tabs"){
      await step(first);
      const pair=await list(2);
      const a=await bind(pair[0]), b=await bind(pair[1]);
      checkpoint("idle-pair");
      await send(a);
      await step(first);
      const four=await list(4);
      assert.equal(four[0].target,a.target);assert.equal(four[1].target,b.target);
      const c=await bind(four[2]), d=await bind(four[3]);
      await send(d,fixed[1]);
      await step(first);
      const remaining=await list(2);
      assert.deepEqual(remaining.map(t=>t.target),[a.target,d.target]);
      await step(first);
      const reopened=await list(4);
      assert(!reopened.some(t=>[b.target,c.target].includes(t.target)));
      const replacements=[await bind(reopened[2]),await bind(reopened[3])];
      await stale(b);await stale(c);
      await step(first);
      checkpoint("concurrent");
      await concurrent([a,d,...replacements]);
      checkpoint("latency");
      const times=[], discovery=[], reuse=[];
      const count=Number(options.samples || 20);
      assert(Number.isInteger(count) && count>=1 && count<=100);
      for(let i=0;i<count;i++){
        let tick=performance.now();
        const current=await m.tool("connector_list");
        discovery.push(+(performance.now()-tick).toFixed(2));
        assert.equal(current.securecrt.length,4);
        tick=performance.now();
        const heartbeat=await m.tool("connector_heartbeat",{session_id:a.session_id});
        reuse.push(+(performance.now()-tick).toFixed(2));
        assert(!heartbeat.unresolved);
        times.push(await send(a,fixed[0],false,true));
      }
      report.command_ms=stats(times);
      report.breakdown_ms=Object.fromEntries(Object.entries(samples).map(([name,values])=>[name,stats(values)]));
      report.list_ms=stats(discovery);
      report.heartbeat_ms=stats(reuse);
      checkpoint("2500-rows");
      await send(d,fixed[2]);
      if(options.native_log==="true")await send(d,fixed[2],true);
    } else if(options.scenario==="stability") {
      await step(first);
      const pair=await list(2), bound=[await bind(pair[0]),await bind(pair[1])];
      report.requested_seconds=duration;
      report.resources=[];
      report.rounds=0;
      report.degraded_observations=[];
      report.recovered=0;
      report.injected_list_delay=options.delay_list==="true";
      checkpoint("stability");
      const started=performance.now(), elapsed=()=>+((performance.now()-started)/1000).toFixed(3);
      const discovery=[],reuse=[],commands=[];
      async function sample(){
        const metrics=(await m.tool("connector_metrics")).backends.securecrt;
        const [host,core]=await Promise.all([resources(first.child.pid,app),resources(m.process.pid,app)]);
        const pending=fs.readdirSync(path.join(ipc,first.id)).filter(n=>/\.(request|response)\.json$/.test(n)).length;
        report.resources.push({seconds:elapsed(),host,core,jobs:metrics.commands,operations:metrics.operations,
          active:metrics.active,outstanding:metrics.requires_idle_ack,pending});
        assert.equal(metrics.active+metrics.requires_idle_ack+pending+expectations.size,0);
        assert.equal(metrics.operations,report.sends);
        assert.equal(metrics.sessions,2);
        report.elapsed_seconds=elapsed();
        report.command_ms=stats(commands);report.list_ms=stats(discovery);report.heartbeat_ms=stats(reuse);
        save();
      }
      let due=0;
      await sample();
      if(report.injected_list_delay)fs.writeFileSync(path.join(first.work,"delay-list"),"",{flag:"wx"});
      let outage=0;
      while(elapsed()<duration){
        const tick=performance.now(), current=await m.tool("connector_list");
        discovery.push(+(performance.now()-tick).toFixed(2));
        if(current.securecrt.length===0) {
          const timedOut=current.securecrt_error==="probe_timeout" ||
            current.securecrt_discovery?.errors?.some(r=>r.instance===first.id && r.error==="instance discovery timed out");
          report.degraded_observations.push({round:report.rounds,seconds:elapsed(),duration_ms:discovery.at(-1),
            kind:timedOut?"probe_timeout":"missing_target",sends:report.sends});
          report.elapsed_seconds=elapsed();
          save();
          // An incomplete read grants no permission to send. Record it and
          // skip the entire round. Only the next independent observation,
          // with both original targets and fresh idle frames, permits progress.
          assert(timedOut && ++outage<=3 && !expectations.size && !uncertain);
          await sleep(Math.max(0,Math.min(30000,(duration-elapsed())*1000)));
          continue;
        }
        assert.deepEqual(current.securecrt.map(t=>t.target),pair.map(t=>t.target));
        for(const row of bound){
          const t=performance.now(), heartbeat=await m.tool("connector_heartbeat",{session_id:row.session_id});
          reuse.push(+(performance.now()-t).toFixed(2));
          assert.equal(heartbeat.session,row.target);
          assert(!heartbeat.unresolved);
        }
        if(outage) {
          assert.equal(report.sends,report.degraded_observations.at(-1).sends);
          for(const row of bound)await inspect(row);
          report.recovered+=outage;
          outage=0;
          await sample();
        }
        report.rounds++;
        if(elapsed()>=due) {
          // Reinspect the exact loopback peer and idle frame before every
          // single authorized printf. Never reconnect or substitute a tab.
          for(const row of bound)commands.push(await send(row));
          await sample();
          due=elapsed()+300;
        }
        await sleep(Math.max(0,Math.min(30000,(duration-elapsed())*1000)));
      }
      for(const row of bound)await inspect(row);
      await sample();
      assert.equal(report.degraded_observations.length,report.recovered);
      if(report.injected_list_delay)assert(report.recovered>0 && fs.existsSync(path.join(first.work,"list-delayed")));
      const diag=await m.tool("connector_doctor");
      const selected=diag.backends.securecrt.instances.find(r=>r.host_pid===first.child.pid);
      report.loop_gap_ms=selected?.max_native_loop_gap_ms;
      report.expired_probes=selected?.expired_read_probes;
      assert(report.elapsed_seconds>=duration);
    } else if(options.scenario==="processes"){
      const active=[];
      async function add(h) {
        await step(h);
        const rows=await list((active.length+1)*2);
        const selected=rows.filter(t=>t.target.startsWith(h.id+"/"));
        assert.equal(selected.length,2);
        active.push({h,row:await bind(selected[0])});
      }
      await add(first);await add(await start());
      await concurrent(active.map(x=>x.row));
      await add(await start());await add(await start());
      const retired=active.splice(1,2);
      for(const x of retired)await stop(x.h);
      await list(4);
      await add(await start());await add(await start());
      for(const x of retired)await stale(x.row);
      await concurrent(active.map(x=>x.row));
    }
    checkpoint("normal-stop");
    for(const h of hosts)if(!h.stopped)await stop(h);
    report.state="passed";
  } catch(e) {
    report.state="failed";
    report.failure_line=e.stack?.match(/securecrt_loopback_lab\.js:(\d+)/)?.[1];
    report.cause=e.code || (/^(failed-|fixture |native )/.test(e.message) ? e.message.slice(0,80) : "check_failed");
    if(!uncertain && !expectations.size)for(const h of hosts)if(h.id && !h.stopped && h.child.exitCode===null){
      try { await stop(h); } catch {report.cleanup_incomplete=true;}
    }
    console.error("Isolated UI lab failed. Private work directory retained:",root);
    process.exitCode=1;
  } finally {
    if(m)await m.close();
    for(const peer of peers)peer.socket.destroy();
    await new Promise(resolve=>server.close(resolve));
    report.finished=new Date().toISOString();
    report.uncertain=uncertain;
    save();
    console.log(JSON.stringify(report));
    if(report.state==="passed" && report.exited===hosts.length &&
        path.dirname(fs.realpathSync(root))===fs.realpathSync(os.tmpdir()) && path.basename(root).startsWith("securecrt-loopback-"))
      fs.rmSync(root,{recursive:true,force:true,maxRetries:5,retryDelay:150});
  }
}
if(require.main===module)run(args()).catch(e=>{console.error("Lab controller failed:",e.code||e.name);process.exitCode=1;});
