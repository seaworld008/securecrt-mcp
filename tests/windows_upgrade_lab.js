#!/usr/bin/env node
"use strict";
// Opt-in comparison of two trusted local packages. No download, browser,
// real user configuration or terminal connection. The old exe is pinned by
// a live stdio client and each old script runs on a tabless WSH host.
const fs=require("node:fs"),os=require("node:os"),path=require("node:path");
const {spawn}=require("node:child_process");
const {args,assert,MCP,command,hash,sleep,readJSON}=require("./node_harness");
const {writeJScript}=require("./portable_windows_smoke");
async function run(o) {
  assert.equal(process.platform,"win32");
  const current=path.resolve(o._[0]),previous=path.resolve(o.previous);
  assert.equal(hash(previous),o.previous_sha256);
  assert.notEqual(hash(previous),hash(current));
  const output=path.resolve(o.output),report={previous:hash(previous),current:hash(current),
    scope:"real locked Windows binary, tabless SecureCRT/Xshell WSH fixtures",
    started:new Date().toISOString(),state:"running",checks:[],backends:{}};
  fs.writeFileSync(output,JSON.stringify(report),{flag:"wx"});
  const save=()=>fs.writeFileSync(output,JSON.stringify(report,null,2)+"\n");
  function check(label){report.checks.push(label);save();}
  const home=fs.mkdtempSync(path.join(os.tmpdir(),"mcp-upgrade-"));
  const root=path.join(home,"升级 A&B ' 🧪"),codex=path.join(home,"client");
  const cfg=path.join(codex,"config.toml");
  const env={...process.env,USERPROFILE:home,HOME:home,SECURECRT_MCP_HOME:root,CODEX_HOME:codex};
  for(const key of ["SECURECRT_MCP_XSHELL_SCRIPTS","SECURECRT_MCP_SECURECRT_SCRIPTS",
    "SECURECRT_MCP_SHORTCUTS","SECURECRT_MCP_XSHELL_EXE","SECURECRT_MCP_SECURECRT_EXE"])delete env[key];
  const hosts=[];
  const base=path.join(root,"bin","securecrt-mcp.exe");
  async function start(backend) {
    const folder=path.join(root,backend==="xshell"?"xshell-scripts":"");
    const script=path.join(folder,fs.existsSync(path.join(folder,"mcp-"+backend+".js"))?
      "mcp-"+backend+".js":"securecrt-mcp-"+backend+".js");
    let text=fs.readFileSync(script,"utf8");
    if(backend==="securecrt")text=text.split("\n").slice(2).join("\n");
    assert(text.includes("eval(MCP_NATIVE_SOURCE);"));
    const controller=path.join(home,backend+"-host.js");
    writeJScript(controller,
      'var expires=new Date().getTime()+100000;function tick(ms){if(new Date().getTime()>expires)throw Error("end of isolated test");WScript.Sleep(ms);}\n'+
      'var crt={Version:"9.6.0",GetTabCount:function(){return 0;},Sleep:tick};var xsh={Session:{Connected:false,Sleep:tick,Path:""},Screen:{}};\n'+
      text.replace("eval(MCP_NATIVE_SOURCE);",'eval(MCP_NATIVE_SOURCE);mcpNotifyStarted=function(){};mcpNotify=function(f,d,msg,style){if(style==16)WScript.Quit(9);};')+
      (backend==="xshell"?"\nMain();":""));
    const child=spawn(path.join(process.env.SystemRoot,"System32","cscript.exe"),
      ["//nologo","//E:JScript",controller],{env,stdio:"ignore",windowsHide:true});
    const h={backend,child,closed:new Promise(resolve=>child.once("close",resolve))};
    hosts.push(h);
    const dir=path.join(root,backend+"-native-ipc","instances");
    for(let i=0;i<400;i++){
      if(child.exitCode!==null)throw Error("tabless WSH startup failed");
      if(fs.existsSync(dir))for(const id of fs.readdirSync(dir)){
        try {
          const ready=readJSON(path.join(dir,id,"ready.json"));
          if(ready.bridge_instance===id && ready.host_pid===child.pid){h.id=id;return;}
        }catch(e){if(!["ENOENT","EACCES","EPERM","EBUSY"].includes(e.code))throw e;}
      }
      await sleep(60);
    }
    throw Error("isolated host registration timed out");
  }
  async function stop(h) {
    if(h.child.exitCode!==null || !h.id || h.stopAttempted)return;
    h.stopAttempted=true;
    const stopped=await command(current,["stop-native-host","--backend",h.backend,"--instance",h.id,"--confirmed-idle"],env);
    assert.equal(stopped.code,0);
    const receipt=JSON.parse(stopped.stdout);
    assert(receipt.stopped && !receipt.sent && receipt.ssh_connections_preserved);
    assert.equal(await h.closed,0);
  }
  let oldClient,client;
  try {
    fs.mkdirSync(codex);
    fs.writeFileSync(cfg,'# preserve-operator\n[mcp_servers.other]\ncommand="other"\n[mcp_servers.securecrt]\n'+
      'default_tools_approval_mode="prompt"\nenabled_tools=["connector_list"]\n'+
      '[mcp_servers.securecrt.tools.connector_exec]\napproval_mode="prompt"\n');
    assert.equal((await command(previous,["install"],env)).code,0);
    assert.equal(hash(base),report.previous);
    const files=["config.toml","bridge.json","xshell_bridge.json"].map(n=>path.join(root,n));
    const configuration=files.map(hash);
    // Older releases predate installation receipts. Query the pinned binary.
    report.prior_version=(await command(base,["--version"],env)).stdout.trim().split(" ").at(-1);
    oldClient=await new MCP(base,env).start();
    for(const backend of ["securecrt","xshell"])await start(backend);
    check("old binary pinned and two old scripts running");
    const installs=await Promise.all([0,1,2].map(()=>command(current,["install"],env,60000)));
    assert(installs.every(i=>i.code===0));
    assert.equal(installs.filter(i=>i.stdout.includes("setup=unchanged")).length,2);
    const selected=path.join(root,"bin",report.current,"securecrt-mcp.exe");
    assert.equal(hash(selected),report.current);
    assert.equal(hash(base),report.previous);
    const installed=readJSON(path.join(root,"installation.json"));
    assert(installed.side_by_side && installed.sha256===report.current);
    assert.equal(hash(path.join(root,"previous","securecrt-mcp.exe")),report.previous);
    for(const backend of ["securecrt","xshell"]){
      const folder=path.join(root,backend==="xshell"?"xshell-scripts":"");
      assert(fs.existsSync(path.join(folder,"mcp-"+backend+".js")));
      assert(!fs.existsSync(path.join(folder,"securecrt-mcp-"+backend+".js")));
    }
    assert.deepEqual(files.map(hash),configuration);
    const toml=fs.readFileSync(cfg,"utf8");
    for(const word of ["# preserve-operator","mcp_servers.other","enabled_tools","connector_list",
      "[mcp_servers.securecrt.tools.connector_exec]","prompt",report.current])assert(toml.includes(word));
    for(const name of ["start-securecrt","start-xshell","stop-securecrt","stop-xshell","check-update","update","terminal-status"])
      assert(fs.readFileSync(path.join(root,name+".cmd"),"utf8").includes(report.current),name);
    check("side-by-side upgrade, three installers, rollback copy, all launchers, policy and token preservation");
    client=await new MCP(selected,env).start();
    const doctor=await client.tool("connector_doctor");
    assert.equal(doctor.installed.matches_core,true);
    assert.equal(doctor.installed.entry_checks.securecrt,true);
    assert.equal(doctor.installed.entry_checks.xshell,true);
    for(const h of hosts){
      const matches=doctor.backends[h.backend].instances.filter(i=>i.host_pid===h.child.pid);
      assert.equal(matches.length,1);
      const row=matches[0];
      report.backends[h.backend]={state:row.state,loaded_version:row.loaded_version,
        active:row.active_captures,unresolved:row.unresolved,source_matches:row.source_sha256_match};
      assert.equal(row.loaded_version,report.prior_version);
      assert.equal(row.state,doctor.core_version===report.prior_version?"source_mismatch":"version_mismatch");
      assert.equal(row.source_sha256_match,false);
      if(report.prior_version==="0.5.7"){
        assert.equal(row.pid_source,"registration_only");
        assert.equal(row.pid_match,null);
        assert.equal(row.active_captures,null);
      }
      const rejected=await command(current,["start","--backend",h.backend,"--pid",String(h.child.pid)],env);
      assert.notEqual(rejected.code,0);
      assert.equal(JSON.parse(rejected.stdout).state,"requires_inspection");
      assert.equal(h.child.exitCode,null);
    }
    assert((await oldClient.request("tools/list")).result.tools.length>0);
    check("old process still responsive, stale or same-version different source flagged, no takeover");
    for(const h of hosts)await stop(h);
    await oldClient.close();oldClient=null;
    const repeat=await command(current,["install"],env);
    assert(repeat.code===0 && repeat.stdout.includes("setup=unchanged"));
    assert.equal(hash(base),report.previous);
    assert.deepEqual(files.map(hash),configuration);
    check("normal stop, side-by-side path stays stable after unlocking");
    report.state="passed";
  }catch(e){
    report.state="failed";report.failure_line=e.stack?.match(/windows_upgrade_lab\.js:(\d+)/)?.[1];
    console.error("Isolated upgrade failed at",report.failure_line,"retained",home);
    process.exitCode=1;
  }finally{
    if(oldClient)await oldClient.close();
    if(client)await client.close();
    for(const h of hosts)if(h.id && !h.stopAttempted)await stop(h);
    report.finished=new Date().toISOString();save();
    if(report.state==="passed" && path.dirname(fs.realpathSync(home))===fs.realpathSync(os.tmpdir()) &&
      path.basename(home).startsWith("mcp-upgrade-"))fs.rmSync(home,{recursive:true,force:true});
  }
  console.log(JSON.stringify(report));
}
if(require.main===module)run(args()).catch(e=>{console.error(e.code||e.name);process.exitCode=1;});
