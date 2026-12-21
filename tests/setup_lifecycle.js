"use strict";
// No real user home, credentials, registry writes, terminal UI or network.
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { assert, command, hash, readJSON, writeJSON } = require("./node_harness");

async function run(binary) {
  const win = process.platform === "win32";
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "mcp-idempotent-"));
  const app = path.join(root, "安装 & upgrade 🧪");
  const codex = path.join(root, "editor");
  const shortcuts = path.join(root, "private-menu");
  const env = {
    ...process.env, USERPROFILE: root, HOME: root,
    SECURECRT_MCP_HOME: app, CODEX_HOME: codex,
  };
  for (const key of ["SECURECRT_MCP_SHORTCUTS", "SECURECRT_MCP_XSHELL_SCRIPTS",
    "SECURECRT_MCP_SECURECRT_SCRIPTS"]) delete env[key];
  const launch = (args, vars = {}) => command(binary, args, { ...env, ...vars }, 60000);
  const receipt = path.join(app, "installation.json");
  const installed = path.join(app, "bin", win ? "securecrt-mcp.exe" : "securecrt-mcp");
  const config = path.join(codex, "config.toml");
  const a = path.join(app, win ? "mcp-securecrt.js" : "mcp-securecrt.py");
  const b = path.join(app, "xshell-scripts", "mcp-xshell.js");
  const files = [installed, receipt, config, a, path.join(app, "config.toml"), path.join(app, "bridge.json")];
  if (win) files.push(b, path.join(app, "xshell_bridge.json"), path.join(app, "entries.json"),
    path.join(app, "stop-securecrt.cmd"), path.join(app, "stop-xshell.cmd"));
  const fingerprint = () => files.map(f => [hash(f), fs.statSync(f).mtimeMs]);
  try {
    fs.mkdirSync(codex);
    fs.writeFileSync(config, '# user comment\n[mcp_servers.securecrt]\nenabled_tools=["connector_list"]\n');
    const installs = await Promise.all([launch(["install"]), launch(["install"]), launch(["install"])]);
    for (const r of installs) assert.equal(r.code, 0, r.stderr);
    assert.equal(installs.filter(r => r.stdout.includes("setup=installed")).length, 1);
    assert.equal(installs.filter(r => r.stdout.includes("setup=unchanged")).length, 2);
    assert.equal(readJSON(receipt).sha256, hash(binary));
    assert.equal(hash(installed), hash(binary));
    assert(fs.readFileSync(config, "utf8").includes("enabled_tools"));
    const initial = fingerprint();
    const same = await launch(["upgrade"]);
    assert.equal(same.code, 0, same.stderr);
    assert.deepEqual(fingerprint(), initial, "a no-op changed file bytes or timestamps");
    assert.equal(fs.readdirSync(codex).filter(n => n.endsWith(".bak")).length, 1);
    fs.writeFileSync(a, "incomplete script");
    const repair = await launch(["install"]);
    assert.equal(repair.code, 0, repair.stderr);
    assert.match(repair.stdout, /setup=repaired/);
    assert.deepEqual(files.map(hash), initial.map(v => v[0]));
    const retired = path.join(app,win ? "securecrt-mcp-securecrt.js" : "securecrt_bridge.py");
    assert(!fs.existsSync(retired), "a fresh installation must not create a legacy alias");
    fs.writeFileSync(retired, "operator-owned script");
    const preserved = await launch(["install"]);
    assert.equal(preserved.code,0,preserved.stderr);
    assert.equal(fs.readFileSync(retired,"utf8"),"operator-owned script");
    console.log("PASS: concurrent first installation serializes, no-op retains file times, single-file drift repaired");

    const valid = fs.readFileSync(config);
    fs.writeFileSync(config, "not valid TOML");
    fs.writeFileSync(a, "keep before validation");
    const failed = fingerprint();
    assert.notEqual((await launch(["install"])).code, 0);
    assert.deepEqual(fingerprint(), failed);
    fs.writeFileSync(config, valid);
    const stored = fs.readFileSync(receipt);
    writeJSON(receipt, { ...readJSON(receipt), version:"999.0.0" });
    const future = fingerprint();
    assert.notEqual((await launch(["install"])).code, 0);
    assert.deepEqual(fingerprint(), future);
    fs.writeFileSync(receipt, stored);
    console.log("PASS: bad Codex TOML and downgrade both preserve the complete installation");

    if (win) {
      const bad = path.join(root, "file-instead-of-directory");
      fs.writeFileSync(bad, "keep");
      const broken = files.map(hash);
      assert.notEqual((await launch(["install"], { SECURECRT_MCP_XSHELL_SCRIPTS: bad })).code, 0);
      assert.deepEqual(files.map(hash), broken, "a late Xshell failure left the first bridge replaced");
      assert.equal(fs.readFileSync(bad,"utf8"),"keep");
      const alternate = {
        SECURECRT_MCP_XSHELL_SCRIPTS: path.join(root, "Xshell custom"),
        SECURECRT_MCP_SECURECRT_SCRIPTS: path.join(root, "SecureCRT custom"),
        SECURECRT_MCP_SHORTCUTS: shortcuts,
      };
      const repaired = await launch(["install"], alternate);
      assert.equal(repaired.code, 0, repaired.stderr);
      assert.equal(hash(a),hash(path.join(alternate.SECURECRT_MCP_SECURECRT_SCRIPTS,path.basename(a))));
      assert.equal(hash(b),hash(path.join(alternate.SECURECRT_MCP_XSHELL_SCRIPTS,path.basename(b))));
      const links = fs.readdirSync(shortcuts).filter(n => n.endsWith(".lnk"));
      assert.equal(links.length,5,repaired.stderr);
      for(const name of links) {
        const raw=fs.readFileSync(path.join(shortcuts,name));
        assert(raw.includes(Buffer.from(path.basename(app),"utf16le")),"lost Unicode in the launcher path");
      }
      const before=links.map(f=>hash(path.join(shortcuts,f)));
      const again=await launch(["install"],alternate);
      assert.equal(again.code,0,again.stderr);
      assert(again.stdout.includes("shortcuts=ready"),again.stderr);
      assert.deepEqual(links.map(f=>hash(path.join(shortcuts,f))),before,"duplicate menu links");
      assert.deepEqual(files.map(hash), initial.map(v=>v[0]));
      for(const backend of ["securecrt","xshell"]) {
        const stop=fs.readFileSync(path.join(app,"stop-"+backend+".cmd"),"utf8");
        assert(stop.includes("choice /c YN") && stop.includes("stop-native-host --backend "+backend+" --choose --confirmed-idle"));
        assert(stop.includes("%~dp0bin\\securecrt-mcp.exe"));
        const cmd=path.join(app,"start-"+backend+".cmd");
        assert(fs.readFileSync(cmd,"utf8").includes("start --backend "+backend));
        // The direct CLI refuses a tampered entry without starting or discovering a GUI.
        const file = backend==="securecrt"?a:b;
        const original=fs.readFileSync(file);
        fs.writeFileSync(file,"corrupt");
        const blocked=await launch(["start","--backend",backend]);
        assert.notEqual(blocked.code,0);
        assert.match(blocked.stderr,/installed entry changed/);
        fs.writeFileSync(file,original);
      }
      const unrelated=path.join(alternate.SECURECRT_MCP_SECURECRT_SCRIPTS,"mcp-securecrt.js");
      fs.writeFileSync(unrelated,"operator entry");
      assert.notEqual((await launch(["install"],alternate)).code,0);
      assert.equal(fs.readFileSync(unrelated,"utf8"),"operator entry");
      const invalid=await launch(["portable-init","--backend","securecrt","--manifest",path.join(app,"bridge.json"),"--expected-sha256",hash(binary)]);
      assert.notEqual(invalid.code,0);
      assert.deepEqual(files.map(hash),initial.map(v=>v[0]));
      console.log("PASS: failed mirror rollback, dual custom folders, idempotent shortcuts, tampered entries and invalid manifests");
    }
  } finally {
    fs.rmSync(root, {recursive: true,force:true});
  }
}
if (require.main === module) run(process.argv[2]).catch(e=>{console.error(e);process.exitCode=1;});
module.exports={run};
