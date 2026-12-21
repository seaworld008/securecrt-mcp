"use strict";
// No network. On Unix, the sole ssh in PATH runs a fixture shell directly.
// The Windows controller checks the same client contract; the Rust test
// private_posix_transfer_and_recovery separately runs the worker through WSL.
const fs = require("node:fs");
const path = require("node:path");
const { spawnSync } = require("node:child_process");
const { createHash } = require("node:crypto");
const { uploadScript } = require("../clients/script_transport");
const { assert, MCP, fixture } = require("./node_harness");

const source="#!/bin/sh\r\nprintf '%s\\n' '中文 😀 $ " + String.fromCharCode(96) +
  " \" single quote: '\\'' end'\r\n"+"# chunk\n".repeat(1200);
const normalized=source.replaceAll("\r\n","\n");
const digest=createHash("sha256").update(normalized).digest("hex");
const options={session_id:"openssh/fixture",operation_id:"script",expected_destination:"fixture",
  overwrite:false,confirmed_transfer:true};

async function wrapperContract() {
  let calls = 0;
  const destination="/tmp/.securecrt-mcp-transfer/中文 'quoted' script.sh";
  const client={tool:async(name,args)=>{
    calls++;
    assert.equal(name,"connector_upload");
    assert.equal(args.content,normalized);
    assert.equal(args.remote_path,destination);
    return {command_id:"job",operation_id:options.operation_id,session_id:options.session_id,
      state:"completed",exit_code:0,sent:true,transfer:{direction:"upload",state:"verified",
        published:true,executed:false,bytes:Buffer.byteLength(normalized),sha256:digest,mode:"0600"}};
  }};
  const r=await uploadScript(client,source,destination,options);
  assert.equal(r.rpc_calls,calls);assert.equal(r.sha256,digest);assert.equal(r.executed,false);
  for(const bad of ["relative","/tmp/../test","/tmp/line\npath","/tmp/","/tmp/.securecrt-mcp-transfer/back\\slash.sh"])
    await assert.rejects(()=>uploadScript(client,source,bad,options));
  for(const args of [{chunk_bytes:512},{confirmed_transfer:false},{session_id:"xshell/tab"},{overwrite:null}])
    await assert.rejects(()=>uploadScript(client,source,destination,{...options,...args}));
  await assert.rejects(()=>uploadScript(async()=>{calls++;},source,destination,options),/callbacks/);
  assert.equal(calls,1);
  for(const reply of ["lost","wrong_digest","unknown"]){
    let count=0;
    await assert.rejects(()=>uploadScript({tool:async(...args)=>{
      count++;
      if(reply==="lost")throw Error("hidden content");
      if(reply==="unknown")return {state:"unknown",sent:null};
      const value=await client.tool(...args);
      value.transfer.sha256="bad";
      return value;
    }},source,destination,options),e=>e.automatic_retry===false &&
       e.operation_id===options.operation_id && !e.message.includes("hidden content"));
    assert.equal(count,1,"uncertainty forbids any further writes, including cleanup");
  }
  console.log("PASS: single typed upload, strict local receipt, no raw/chunk callbacks or uncertain retries");
}

async function run(binary) {
  await wrapperContract();
  if(process.platform==="win32")return;
  const f=await fixture(path.resolve(binary || "target/debug/securecrt-mcp"));
  // macOS may expose its temporary directory through /var -> /private/var.
  // Resolve only our own test root. The production worker must reject links.
  const bin=path.join(f.home,"bin-fixture"),dir=path.join(fs.realpathSync(f.home),".securecrt-mcp-transfer");
  const dest=path.join(dir,"中文 'quoted' script.sh");
  const py=spawnSync("python3",["-I","-S","-c","import sys;print(sys.executable)"],{encoding:"utf8"});
  assert.equal(py.status,0);
  fs.mkdirSync(bin,{mode:0o700});
  fs.mkdirSync(dir,{mode:0o700});
  fs.symlinkSync(py.stdout.trim(),path.join(bin,"python3"));
  fs.writeFileSync(path.join(bin,"ssh"),"#!/bin/sh\n[ \"$*\" = '-T -- fixture' ] || exit 1\nexec /bin/sh\n",{mode:0o700});
  const m=new MCP(path.resolve(binary || "target/debug/securecrt-mcp"),{...f.env,PATH:bin});
  try {
    await m.start();
    const {session_id}=await m.tool("connector_open",{backend:"openssh",target:"fixture",mode:"exec"});
    const args={...options,session_id};
    const receipt=await uploadScript(m,source,dest,args);
    assert.equal(receipt.sha256,digest);assert.equal(receipt.executed,false);
    assert.equal(fs.readFileSync(dest,"utf8"),normalized);
    assert.equal(fs.statSync(dest).mode & 0o777,0o600);
    assert.equal((await uploadScript(m,source,dest,args)).command_id,receipt.command_id);
    await assert.rejects(()=>uploadScript(m,source,dest,{...args,operation_id:"exists"}),e=>e.error_code==="path_conflict");
    const large="printf '%s\\n' 'ok'\n"+"# large 中文\n".repeat(18000);
    const published=await uploadScript(m,large,dest,{...args,operation_id:"replace",overwrite:true});
    const down=await m.tool("connector_download",{session_id,operation_id:"fetch",
      expected_destination:"fixture",remote_path:dest,expected_sha256:published.sha256,
      confirmed_transfer:true,max_bytes:524288});
    assert.equal(down.transfer.state,"verified");
    let text=down.output.text, cursor=down.output.next_cursor;
    while(cursor!==null) {
      const page=await m.tool("connector_read",{command_id:down.command_id,cursor,max_bytes:4097});
      assert(!page.gap && !page.truncated && !page.base64);text+=page.text;
      assert(page.next_cursor===null || page.next_cursor>cursor);cursor=page.next_cursor;
    }
    assert.equal(text,large);
    assert.deepEqual(fs.readdirSync(dir),[path.basename(dest)]);
    for(const forbidden of ["rm -rf /\n","printf 'data' | sh\n","import os\n","x\\\ny\n"]) {
      await assert.rejects(()=>uploadScript(m,forbidden,dest,{...args,operation_id:"deny",overwrite:true}));
      assert.equal(fs.readFileSync(dest,"utf8"),large);
    }
    const status=await m.tool("connector_get_status",{backend:"openssh",operation_id:"replace"});
    assert.equal(status.transfer.sha256,published.sha256);
    assert.equal(status.transfer.executed,false);
    const peer=await m.tool("connector_open",{backend:"openssh",target:"fixture",mode:"exec"});
    const race=path.join(dir,"exclusive.txt");
    const writers=[session_id,peer.session_id].map((sid,i)=>({
      session_id:sid,expected_destination:"fixture",operation_id:"publish-"+i,
      remote_path:race,overwrite:false,confirmed_transfer:true,content:"winner "+i
    }));
    const writes=await Promise.all(writers.map(p=>m.tool("connector_upload",p)));
    const winner=writes.findIndex(v=>v.transfer?.state==="verified");
    assert(winner>=0);
    assert.equal(writes[1-winner].transfer.state,"failed");
    assert(["path_conflict","unsafe_path"].includes(writes[1-winner].transfer.error_code));
    assert.equal(fs.readFileSync(race,"utf8"),writers[winner].content);
    assert(!fs.readdirSync(dir).some(n=>n.endsWith(".part")));
    const [python,upload,download]=require("./operations_examples").examples().slice(-3);
    const binding={session_id,expected_destination:"fixture"};
    const printed=await m.tool("connector_exec_script",{...python,...binding});
    assert.equal(printed.state,"completed",printed.error_code);
    assert.equal(printed.exit_code,0);
    assert.equal(printed.script.file_created,false);
    const output=python.source.split("\n").map(line=>JSON.parse(line.slice(6,-1))+"\n").join("");
    assert.equal(printed.output.text,output);
    const remote_path=path.join(dir,path.basename(upload.remote_path));
    const stored=await m.tool("connector_upload",{...upload,...binding,remote_path});
    assert.equal(stored.transfer.state,"verified");
    assert.equal(stored.transfer.executed,false);
    const fetched=await m.tool("connector_download",{...download,...binding,remote_path});
    assert.equal(fetched.transfer.sha256,stored.transfer.sha256);
    assert.equal(fetched.output.text,upload.content);
    console.log("PASS: handbook Python, upload and download examples through compiled MCP with local POSIX double");
    const diagnostic=(await m.tool("connector_doctor")).backends.openssh;
    assert.equal(diagnostic.sessions,2);
    assert.equal(diagnostic.local_unresolved,0);
    assert.equal(diagnostic.local_active,0);
    assert(!JSON.stringify(diagnostic).includes("fixture"));
    await m.tool("connector_close",{session_id:peer.session_id});
    await m.tool("connector_close",{session_id});
    console.log("PASS: two explicit sessions racing a private no-clobber publish have one winner, no stage leak");
    console.log("PASS: compiled OpenSSH fixture, literal Unicode/LF, guarded private publish, no-clobber, SHA-256, 0600 and paged download");
  } finally {
    await m.close();await f.close();
  }
}
if(require.main===module)run(process.argv[2]).catch(e=>{console.error(e);process.exitCode=1;});
module.exports={run};
