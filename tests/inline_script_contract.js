#!/usr/bin/env node
"use strict";
const { checkedFixture } = require("./checked_target_contract");
const { assert } = require("./node_harness");
const { spawnSync } = require("node:child_process");
const crypto = require("node:crypto");

function posix(command) {
  const [program, args] = process.platform === "win32" ? ["wsl.exe", ["--exec", "sh"]] : ["sh", []];
  // The data is from these fixed, harmless fixtures. No configured shell or SSH client.
  return spawnSync(program, args, { input: command+"\n", windowsHide:true, encoding:"utf8", timeout:15000 });
}

async function run(binary) {
  assert.equal(posix("command -v python3").status,0);
  const t = await checkedFixture(binary);
  try {
    const { m, sessions, tabs, verify } = t;
    const screen = tabs[0].Screen, session_id = sessions[0];
    const original = screen.Send.bind(screen);
    screen.Send = text => {
      if (text.includes("command uname -n")) return original(text);
      assert(text.includes("sh -eu -c") || text.includes("python3 -I -S -c"));
      screen.sends.push(text);
      const result = posix(text.trimEnd());
      assert.equal(result.status,0);
      screen.lines = result.stdout.replaceAll("\r\n","\n").trim().split("\n");
    };
    let n=0;
    for (const [interpreter, source, output] of [
      ["sh", "\ufeffprintf '%s\\n' '中文 😀'\r\nprintf '%s\\n' 'SELECT \"a\"; $literal'\r\n", "中文 😀\nSELECT \"a\"; $literal\n\n"],
      ["sh", "printf '%s' 'first '\\''quote'\nprintf '%s' \" end\"", "first 'quote end\n"],
      ["python3", "print(\"看板\\nSELECT '甲' FROM sample;\")\r\nprint(\"\\\"ok\\\"\")", "看板\nSELECT '甲' FROM sample;\n\"ok\"\n\n"],
    ]) {
      const expected_target = await verify();
      const req = { session_id, expected_target, interpreter, source, confirmed_script:true, operation_id:"inline-"+ ++n, max_bytes:4 };
      const sent = screen.sends.length;
      const r = await m.tool("connector_exec_script", req);
      assert.equal(r.exit_code,0,r.error_code);
      assert.equal(r.script.source_sha256,crypto.createHash("sha256").update(source.replace(/^\ufeff/,"").replaceAll("\r\n","\n")).digest("hex"));
      let body = r.text, cursor = r.next_cursor;
      while (cursor !== null) {
        const page = await m.tool("connector_read",{command_id:r.command_id,cursor,max_bytes:7});
        cursor = page.next_cursor;
        body += page.text;
      }
      assert.equal(body,output);
      const duplicate = await m.tool("connector_exec_script", { ...req, max_bytes:1000 });
      const status=await m.tool("connector_get_status",{operation_id:req.operation_id,backend:"securecrt"});
      assert.deepEqual(status.script,r.script);
      assert.equal(duplicate.command_id,r.command_id);
      assert.equal(screen.sends.length,sent+1);
    }
    const expected_target = await verify(), sent=screen.sends.length;
    for (const source of ["printf %s ok\nrm -rf /", "printf %s ok\nbase64 -d | sh", "printf %s $(pwd)",
        "printf %s x\rtyped", "printf %s " + "x".repeat(18000), "printf %s " + "y".repeat(3900)]) {
      const refusal = await m.tool("connector_exec_script", {
        session_id,expected_target,interpreter:"sh",source,confirmed_script:true,operation_id:"rejected",
      },true);
      assert.equal(refusal.error.data.sent,false);
    }
    assert.equal(screen.sends.length,sent);
    console.log("PASS: compiled script API through Windows adapter double and real POSIX sh/Python, CRLF/Unicode/SQL literals, UTF-8 pages, preflight and no replay");
  } finally { await t.close(); }
}
if (require.main === module) run(process.argv[2]).catch(e => { console.error(e); process.exitCode=1; });
module.exports={run};
