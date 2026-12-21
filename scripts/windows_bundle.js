"use strict";

// Keep setup, explicitly requested launch and status distinct. The launcher
// selects verified processes and never opens an SSH connection itself.
function entry(commands, success, failure) {
  return Buffer.from([
    "@echo off",
    "setlocal DisableDelayedExpansion",
    'cd /d "%~dp0"',
    'chcp 65001 >nul',
    'if not exist "%~dp0securecrt-mcp.exe" goto missing',
    ...commands.flatMap((args) => [
      '"%~dp0securecrt-mcp.exe" ' + args,
      'set "mcp_exit=%errorlevel%"',
      'if not "%mcp_exit%"=="0" goto failed',
    ]),
    "echo.",
    "echo " + success,
    "echo Read START-HERE.md for the next step.",
    "pause",
    "exit /b 0",
    ":missing",
    "echo Missing securecrt-mcp.exe. Extract the complete ZIP first.",
    'set "mcp_exit=2"',
    ":failed",
    "echo.",
    "echo " + failure,
    "echo Keep the error above. See START-HERE.md for troubleshooting.",
    "pause",
    "exit /b %mcp_exit%",
    "",
  ].join("\r\n"), "ascii");
}

function windowsUserFiles() {
  const files = Object.entries({
    "install.cmd": entry(
      ["install", "doctor --offline", "doctor --backend xshell --offline", "paths"],
      "Local installation checked. Use start-securecrt.cmd or start-xshell.cmd and reload Codex.",
      "Installation or local checks did not complete. Do not continue yet.",
    ),
    "terminal-status.cmd": entry(
      ["terminals --summary"],
      "Check the installed entries, running bridges and detected terminals above.",
      "Cannot check the current installation.",
    ),
    "check-update.cmd": entry(
      ["update"], "Stable release checked. Run update.cmd to apply an available update.",
      "Online check failed. No installer started.",
    ),
    "update.cmd": entry(
      ["update --apply"], "Update check complete. Reload old bridges when idle, then restart the MCP client.",
      "Update did not finish. Review the result above before continuing.",
    ),
    "show-paths.cmd": entry(
      ["paths"],
      "Use the script path for your terminal in its Run Script menu.",
      "Could not determine the configured paths.",
    ),
    "check-securecrt.cmd": entry(
      ["doctor --backend securecrt"],
      "SecureCRT runtime check passed. This does not test remote commands or client approvals.",
      "SecureCRT runtime check did not pass. Check the script and application directory.",
    ),
    "check-xshell.cmd": entry(
      ["doctor --backend xshell"],
      "Xshell runtime check passed. This does not test remote commands or client approvals.",
      "Xshell runtime check did not pass. Check the script and application directory.",
    ),
    "initialize-only.cmd": entry(
      ["init", "doctor --offline", "doctor --backend xshell --offline", "paths"],
      "Local initialization checked. Register this stable EXE path in your MCP client with serve.",
      "Initialization or local checks did not complete. Do not continue yet.",
    ),
  }).map(([name, data]) => ({ name, data }));
  for (const backend of ["securecrt", "xshell"]) {
    for (const setup of [false,true]) {
      files.push({
        name: (setup ? "install-and-start-" : "start-") + backend + ".cmd",
        data: entry(
          ["start --backend " + backend + " --interactive" + (setup ? " --setup" : "")],
          "Bridge verified. Check the intended tab and connect your server normally.",
          "Startup not confirmed. Inspect the terminal first. Use show-paths.cmd for manual loading.",
        ),
      });
    }
    files.push({name: "stop-" + backend + ".cmd", data: entry([
      'stop-native-host --backend ' + backend + ' --choose --confirmed-idle',
    ], "Stop request finished. Review the result above; SSH connections remain open.",
    "Bridge was not confirmed stopped. Inspect its state; do not retry an unknown result.")});
    const file = files[files.length - 1];
    file.data = Buffer.from(file.data.toString("ascii").replace(
      '"%~dp0securecrt-mcp.exe" stop-native-host',
      'echo Confirm no command is running or unresolved before stopping the bridge.\r\nchoice /c YN /n /m "Stop the idle bridge? [Y/N] "\r\nif errorlevel 2 exit /b 0\r\nif errorlevel 1 goto confirmed\r\nexit /b 1\r\n:confirmed\r\n"%~dp0securecrt-mcp.exe" stop-native-host',
    ), "ascii");
  }
  return files;
}

module.exports = { windowsUserFiles };
