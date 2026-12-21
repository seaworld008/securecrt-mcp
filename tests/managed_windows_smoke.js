"use strict";
// Real WSH/COM and Rust, synthetic empty terminal objects. Never start a user desktop.
const fs=require("node:fs"),os=require("node:os"),path=require("node:path");
const {spawn}=require("node:child_process");
const {assert,command,sleep,readJSON}=require("./node_harness");
const {writeJScript}=require("./portable_windows_smoke");
async function run(binary) {
  if (process.platform!=="win32") return;
  const temp=fs.mkdtempSync(path.join(os.tmpdir(),"mcp-managed-"));
  const home=path.join(temp,"用户's & shell"), app=path.join(home,"MCP");
  const env={...process.env,USERPROFILE:home,SECURECRT_MCP_HOME:app,CODEX_HOME:path.join(home,"codex")};
  for (const key of ["SECURECRT_MCP_XSHELL_SCRIPTS","SECURECRT_MCP_SECURECRT_SCRIPTS","SECURECRT_MCP_SHORTCUTS","SECURECRT_MCP_SECURECRT_EXE","SECURECRT_MCP_XSHELL_EXE"]) delete env[key];
  const cscript=path.join(process.env.SystemRoot,"System32/cscript.exe");
  const drivers={},processes=[];
  const launch=async(backend)=>{
    const childEnv={...env};
    // An already open terminal did not inherit the installer's app directory.
    delete childEnv.SECURECRT_MCP_HOME;
    const child=spawn(cscript,["//nologo","//E:JScript",drivers[backend]],{env:childEnv,windowsHide:true});
    const closed=new Promise(resolve=>child.on("close",resolve));
    const rec={backend,child,closed};
    processes.push(rec);
    return rec;
  };
  async function ready(host) {
    const dir=path.join(app,host.backend+"-native-ipc","instances");
    const until=Date.now()+30000;
    while(Date.now()<until) {
      assert.equal(host.child.exitCode,null,"fixture exited before its authenticated heartbeat");
      if (fs.existsSync(dir)) for(const id of fs.readdirSync(dir)){
        try {
          const registration=readJSON(path.join(dir,id,"ready.json"));
          if (registration.host_pid===host.child.pid && registration.bridge_instance===id) {
            host.id=id;return;
          }
        } catch(err) {if(!["ENOENT","EPERM","EACCES"].includes(err.code))throw err;}
      }
      await sleep(65);
    }
    throw Error("no WSH registration for "+host.backend);
  }
  const check=async(backend,hosts)=>{
    const r=await command(binary,["start","--backend",backend],env);
    assert.equal(r.code,0,r.stderr);
    const parsed=JSON.parse(r.stdout);
    assert.equal(parsed.state,"already_running");
    assert.equal(parsed.remote_input,false);
    // An unrelated live bridge cannot satisfy a request for a particular copy.
    const missing=path.join(temp,"missing",backend+".exe");
    const wrong=await command(binary,["start","--backend",backend,"--pid",String(hosts[0].child.pid),"--executable",missing],env);
    assert.notEqual(wrong.code,0,"an explicit executable was ignored");
    const selected=await command(binary,["start","--backend",backend],{...env,["SECURECRT_MCP_"+backend.toUpperCase()+"_EXE"]:missing});
    assert.notEqual(selected.code,0,"a configured executable was ignored");
    assert.deepEqual(parsed.hosts.map(h=>h.instance).sort(),hosts.map(h=>h.id).sort());
    assert(parsed.hosts.every(h=>h.current && h.active_captures===0 && h.unresolved===0));
  };
  async function stop(host) {
    const r=await command(binary,["stop-native-host","--backend",host.backend,"--instance",host.id,"--confirmed-idle"],env);
    assert.equal(r.code,0,r.stderr);
    assert.equal(await host.closed,0);
    const base=path.join(app,host.backend+"-native-ipc","instances",host.id);
    assert(!fs.existsSync(path.join(base,"ready.json")));
    assert.equal(readJSON(path.join(base,"status.json")).state,"stopped");
  }
  try {
    const install=await command(binary,["install"],env);
    assert.equal(install.code,0,install.stderr);
    for(const backend of ["securecrt","xshell"]){
      const file=path.join(app,backend==="xshell"?"xshell-scripts":"","mcp-"+backend+".js");
      let text=fs.readFileSync(file,"utf8");
      assert(Buffer.byteLength(text)<262144);
      if(backend==="securecrt") text=text.split("\n").slice(2).join("\n");
      drivers[backend]=path.join(temp,backend+".js");
      writeJScript(drivers[backend],
        'var until=new Date().getTime()+80000;function tick(ms){if(new Date().getTime()>until)throw Error("fixture cancelled");WScript.Sleep(ms);}\n'+
        'var crt={Version:"9.6.0",GetTabCount:function(){return 0;},Sleep:tick};var xsh={Session:{Connected:false,Sleep:tick,Path:""},Screen:{}};\n'+
        text.replace("eval(MCP_NATIVE_SOURCE);",'eval(MCP_NATIVE_SOURCE);mcpNotifyStarted=function(){};mcpNotify=function(f,d,msg,style){if(style==16)WScript.Quit(9);};')+
        (backend==="xshell"?"\nMain();":"")+"\nMain();main();\n");
    }
    const hosts=await Promise.all(["securecrt","xshell","securecrt","xshell"].map(launch));
    await Promise.all(hosts.map(ready));
    for(const backend of ["securecrt","xshell"]) {
      const group=hosts.filter(h=>h.backend===backend);
      await check(backend,group);
      const simultaneous=await Promise.all(Array.from({length:4},(_,i)=>command(binary,
        ["start","--backend",backend,"--pid",String(group[i%2].child.pid)],env)));
      for(const [i,attempt] of simultaneous.entries()){
        assert.equal(attempt.code,0,attempt.stderr);
        const report=JSON.parse(attempt.stdout);
        assert.equal(report.state,"already_running");
        assert.equal(report.remote_input,false);
        assert.deepEqual(report.hosts.map(h=>h.instance),[group[i%2].id]);
      }
      console.log("PASS: "+backend+" simultaneous start requests all reuse their selected WSH generation");
      const ambiguous=await command(binary,["stop-native-host","--backend",backend,"--confirmed-idle"],env);
      assert.notEqual(ambiguous.code,0,"must not guess which window to stop");
      await stop(group[0]);
      await check(backend,[group[1]]);
      const alive=path.join(app,backend+"-native-ipc","instances",group[1].id);
      assert.equal(readJSON(path.join(alive,"status.json")).state,"running");
      await stop(group[1]);
    }
    assert(!fs.readdirSync(app).some(n=>n.startsWith("native-start-")));
    console.log("PASS: managed WSH 4 hosts, no inherited home, per-process lifetime and normal single-host stop");
    // Corrupt a non-executable field without changing size. Fail before the
    // managed program is invoked, then demonstrate a normal install repairs it.
    const exe=path.join(app,"bin","securecrt-mcp.exe");
    const data=fs.readFileSync(exe);
    data[data.length-1]^=1;
    fs.writeFileSync(exe,data);
    const blocked=await launch("securecrt");
    assert.equal(await blocked.closed,9);
    const repaired=await command(binary,["install"],env);
    assert.equal(repaired.code,0,repaired.stderr);
    assert(fs.readFileSync(exe).equals(fs.readFileSync(binary)));
    console.log("PASS: equal-length program corruption fails closed and setup repairs it");
  } finally {
    for(const p of processes) if(p.child.exitCode===null)p.child.kill();
    await Promise.all(processes.map(p=>p.closed));
    fs.rmSync(temp,{recursive:true,force:true,maxRetries:4,retryDelay:100});
  }
}
if(require.main===module)run(process.argv[2]).catch(e=>{console.error(e);process.exitCode=1;});
module.exports={run};
