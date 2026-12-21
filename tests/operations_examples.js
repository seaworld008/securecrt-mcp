#!/usr/bin/env node
"use strict";
// Bind the bilingual handbook's placeholders to the two synthetic SDK tabs.
// The three OpenSSH examples are schema-checked here and exercised with a
// private local POSIX fixture by script_transport_contract.js.
const fs=require("node:fs"),path=require("node:path");
const { ROOT,assert,sleep }=require("./node_harness");
const { checkedFixture }=require("./checked_target_contract");

const methods=["read_screen","verify_target","exec","get_status","read","exec_multi",
  "get_batch_status","exec_script","exec_script","upload","download"];
function examples(suffix="") {
  const text=fs.readFileSync(path.join(ROOT,"docs","operations"+suffix+".md"),"utf8");
  const blocks=Array.from(text.matchAll(/^```json\r?\n([\s\S]+?)^```/gm),m=>JSON.parse(m[1]));
  assert.equal(blocks.length,methods.length);
  return blocks;
}

async function run(binary) {
  const params=examples();
  assert.deepEqual(params,examples(".en"));
  const t=await checkedFixture(binary);
  try {
    const {m,sessions,tabs}=t;
    const actual=(await m.request("tools/list")).result.tools;
    for(const [i,name] of methods.entries()) {
      const schema=actual.find(v=>v.name==="connector_"+name).inputSchema;
      for(const key of schema.required||[])assert(Object.hasOwn(params[i],key),name+" missing "+key);
      for(const key of Object.keys(params[i]))assert(Object.hasOwn(schema.properties,key),name+" unknown "+key);
    }
    const session_id=sessions[0];
    const screen=await m.tool("connector_read_screen",{...params[0],session_id});
    assert.equal(screen.text,"");
    assert.equal(tabs[0].Screen.sends.length,0);
    const expected=t.identity();
    const probe=await m.tool("connector_verify_target",{...params[1],session_id,screen_token:screen.screen_token,expected});
    assert.equal(probe.verification.eligible,true);
    const proof={verification_id:probe.command_id,identity:expected};
    const body="中".repeat(2600);
    tabs[0].Screen.nextOutput=[body];
    const receipt=await m.tool("connector_exec",{...params[2],session_id,expected_target:proof});
    assert.equal(receipt.state,"completed");
    assert.equal(receipt.next_cursor,4095);
    const status=await m.tool("connector_get_status",params[3]);
    assert.equal(status.command_id,receipt.command_id);
    const continuation=await m.tool("connector_read",{...params[4],command_id:status.command_id,cursor:receipt.next_cursor});
    assert.equal(continuation.next_cursor,null);
    assert.equal(receipt.text+continuation.text,body+"\n\n");
    tabs[0].Screen.nextOutput=null;
    const targets=[];
    for (const [i,target] of params[5].targets.entries()) {
      const identity={...t.identity(i),environment_source:target.expected_target.identity.environment_source};
      const input=await t.params(i);
      const verified=await m.tool("connector_verify_target",{...input,expected:identity});
      assert.equal(verified.verification.eligible,true);
      targets.push({session_id:sessions[i],expected_target:{identity,verification_id:verified.command_id}});
    }
    let batch=await m.tool("connector_exec_multi",{...params[5],targets});
    assert.equal(batch.batch_id,params[6].batch_id);
    const until=Date.now()+10000;
    while(batch.state==="running" && Date.now()<until) {
      await sleep(10);
      batch=await m.tool("connector_get_batch_status",params[6]);
    }
    assert.equal(batch.state,"completed");
    assert.equal(batch.results.length,2);
    const source=await m.tool("connector_exec_script",{...params[7],session_id,expected_target:await t.verify()});
    assert.equal(source.state,"completed",source.error_code);
    assert.equal(source.script.file_created,false);
    assert(tabs.every(tab=>tab.Screen.sends.every(s=>!s.includes("\x03"))));
    console.log("PASS: 11 bilingual JSON examples, compiled tool schema and synthetic checked workflow with real UTF-8 next_cursor");
  } finally {await t.close();}
}
if(require.main===module)run(process.argv[2]).catch(e=>{console.error(e);process.exitCode=1;});
module.exports={run,examples};
