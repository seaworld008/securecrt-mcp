// Generated distributions embed both the native bridge and the Rust executable.
// No downloads, Python interpreter, registry edits or administrator access.
var MCP_STARTED = false;
function mcpStart() {
    if (MCP_STARTED) return;
    MCP_STARTED = true;
    var shell = new ActiveXObject("WScript.Shell");
    var stage="load native bridge";
    try {
        eval(MCP_NATIVE_SOURCE);
        var host = MCP_BACKEND == "xshell" ? xsh : crt;
        var fso = new ActiveXObject("Scripting.FileSystemObject");
        function mkdir(path) {
            if (!fso.FolderExists(path)) {
                var parent = fso.GetParentFolderName(path);
                if (parent && !fso.FolderExists(parent)) mkdir(parent);
                try { fso.CreateFolder(path); }
                catch (e) { if (!fso.FolderExists(path)) throw e; }
            }
        }
        var installed = typeof MCP_INSTALLED_HOME == "string";
        var root = installed ? MCP_INSTALLED_HOME : String(shell.Environment("Process")("SECURECRT_MCP_HOME"));
        if (!root) root = shell.ExpandEnvironmentStrings("%USERPROFILE%") + "\\.securecrt-mcp";
        root = fso.GetAbsolutePathName(root);
        if (!/^[A-Za-z]:\\/.test(root) || /[%"]/.test(root)) throw "Use a local absolute application path without percent expansion";
        mkdir(root);
        var managed = installed && typeof MCP_PROGRAM == "string";
        if (!/^[a-f0-9]{64}$/.test(MCP_BINARY_SHA256)) throw "Invalid program identity";
        var bin = fso.BuildPath(root, "bin");
        if (managed && MCP_PROGRAM != "bin\\securecrt-mcp.exe" &&
            MCP_PROGRAM != "bin\\"+MCP_BINARY_SHA256+"\\securecrt-mcp.exe") throw "Invalid managed entry";
        var exe = managed ? fso.BuildPath(root, MCP_PROGRAM) :
            fso.BuildPath(fso.BuildPath(bin, MCP_BINARY_SHA256), "securecrt-mcp.exe");
        var dir = fso.GetParentFolderName(exe);
        if (!managed) mkdir(dir);
        stage="extract embedded program";
        // Check cached bytes BEFORE starting any process. A matching size
        // alone cannot establish identity. MSXML does the binary encoding.
        function verify(path) {
            if (!fso.FileExists(path) || Number(fso.GetFile(path).Size) != MCP_BINARY_SIZE) return false;
            if (Number(fso.GetFile(path).Attributes) & 1024) throw "Unexpected linked executable";
            var stream = new ActiveXObject("ADODB.Stream");
            stream.Type = 1; stream.Open();
            try {
                stream.LoadFromFile(path);
                var xml = new ActiveXObject("MSXML2.DOMDocument.6.0");
                var node = xml.createElement("payload");
                node.dataType = "bin.base64";
                node.nodeTypedValue = stream.Read();
                return String(node.text).replace(/\s/g, "") === MCP_BINARY_BASE64.join("");
            } finally { stream.Close(); }
        }
        if ((Number(fso.GetFolder(root).Attributes) & 1024) ||
            (Number(fso.GetFolder(fso.GetParentFolderName(dir)).Attributes) & 1024) ||
            (Number(fso.GetFolder(dir).Attributes) & 1024)) throw "Unexpected linked application directory";
        if (managed) {
            // Do not parse megabytes of base64 at every managed startup.
            // Encode the filename as numeric UTF-16 units, never shell source.
            stage="verify installed program";
            if (!fso.FileExists(exe) || Number(fso.GetFile(exe).Size)!=MCP_BINARY_SIZE ||
                (Number(fso.GetFile(exe).Attributes)&1024)) throw "Missing or changed program. Run install to repair.";
            var ps = shell.ExpandEnvironmentStrings("%SystemRoot%")+"\\System32\\WindowsPowerShell\\v1.0\\powershell.exe";
            var units=[];
            for (var u=0;u<exe.length;u++) units.push(exe.charCodeAt(u));
            var hashCmd = "$ErrorActionPreference='Stop';$path=-join [char[]]("+units.join(",")+");$bytes=[IO.File]::ReadAllBytes($path);"+
                "if([BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash($bytes)).Replace('-','') -ine '"+
                MCP_BINARY_SHA256+"'){exit 1}";
            if (shell.Run('"'+ps+'" -NoProfile -NonInteractive -Command "'+hashCmd+'"',0,true)!=0)
                throw "Cannot verify the installed program. Run install to repair.";
        } else if (!verify(exe)) {
            var xml = new ActiveXObject("MSXML2.DOMDocument.6.0");
            var node = xml.createElement("payload");
            node.dataType = "bin.base64"; node.text = MCP_BINARY_BASE64.join("");
            var staged = fso.BuildPath(dir, fso.GetTempName());
            var stream = new ActiveXObject("ADODB.Stream");
            stream.Type = 1; stream.Open();
            try { stream.Write(node.nodeTypedValue); stream.SaveToFile(staged, 1); }
            finally { stream.Close(); }
            try {
                // A concurrent launcher may already have published the same bytes.
                if (!fso.FileExists(exe)) {
                    try { fso.MoveFile(staged, exe); }
                    catch (publish) { if (!fso.FileExists(exe)) throw publish; }
                }
                if (!verify(exe)) throw "Cached program differs from the bundle. Repair the installation before starting.";
            } finally { if (fso.FileExists(staged)) fso.DeleteFile(staged, true); }
        }
        var manifest = fso.BuildPath(root, "native-start-" + new Date().getTime() + "-" + Math.floor(Math.random()*1000000) + ".json");
        function init() {
            return shell.Run('"' + exe + '" portable-init --backend ' + MCP_BACKEND +
                ' --manifest "' + manifest + '" --expected-sha256 ' + MCP_BINARY_SHA256 + (installed ? ' --installed-entry' : ''), 0, true);
        }
        stage="initialize embedded program";
        var status = init();
        if (status != 0 || !fso.FileExists(manifest)) mcpFail("Portable initialization failed (exit " + status + ")");
        stage="read startup manifest";
        var config;
        try { config = mcpParse(mcpReadUtf8(manifest)); }
        finally { if (fso.FileExists(manifest)) fso.DeleteFile(manifest, true); }
        stage="start native adapter";
        var actualSourceHash=mcpSha256(MCP_NATIVE_SOURCE);
        if(actualSourceHash!=config.adapter_sha256) throw "native source checksum mismatch: "+actualSourceHash+" != "+config.adapter_sha256;
        mcpServeWindows(host, MCP_BACKEND, config, MCP_NATIVE_SOURCE);
    } catch (error) {
        // Script cancellation must remain quiet; startup/runtime errors remain visible.
        var message = stage+": "+String(error.description || error.message || error);
        try {
            if (root && typeof mcpWriteJson=="function") mcpWriteJson(new ActiveXObject("Scripting.FileSystemObject"), root+"\\"+MCP_BACKEND+"-startup-error.json", {stage:stage,error:message,time_ms:new Date().getTime()});
        } catch(logError) {}
        if (!/cancel|interrupt|aborted/i.test(message)) {
            if (root && typeof mcpNotify=="function") mcpNotify(new ActiveXObject("Scripting.FileSystemObject"),root,"SecureCRT MCP: "+message,16);
            else shell.Popup("SecureCRT MCP: " + message, 5, "SecureCRT MCP", 16);
        }
    }
}
function Main() { mcpStart(); }
function main() { mcpStart(); }
// SecureCRT executes the script body; Xshell invokes Main itself.
if (MCP_BACKEND == "securecrt") mcpStart();
