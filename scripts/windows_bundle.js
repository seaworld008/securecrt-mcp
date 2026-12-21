"use strict";

// Keep setup, explicitly requested launch and status distinct. The launcher
// selects verified processes and never opens an SSH connection itself.
function entry(commands, success, failure, confirmStop = false) {
  return Buffer.from([
    "@echo off",
    "setlocal DisableDelayedExpansion",
    'cd /d "%~dp0.." || exit /b 2',
    'chcp 65001 >nul',
    'if not exist ".\\securecrt-mcp.exe" goto missing',
    ...(confirmStop ? [
      'echo Confirm no command is running or unresolved before stopping the bridge.',
      '"%SystemRoot%\\System32\\choice.exe" /C YN /N /M "Stop the idle bridge? [Y/N] "',
      "if errorlevel 2 exit /b 0",
      "if not errorlevel 1 exit /b 1",
    ] : []),
    ...commands.flatMap((args) => [
      '".\\securecrt-mcp.exe" ' + args,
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

// Only fixed labels and fixed relative paths reach CMD. No user input is
// expanded into shell source. The default and a closed input stream do nothing.
const choices = [
  ["install-and-start-securecrt", "Codex + SecureCRT    安装并启动 / Install and start"],
  ["install-and-start-xshell",    "Codex + Xshell       安装并启动 / Install and start"],
  ["install",                     "Codex                仅安装或修复 / Install or repair"],
  ["initialize-only",             "Claude / Other MCP   仅初始化，不配置 Codex / Initialize only"],
  ["start-securecrt",             "SecureCRT            启动或复用 / Start or reuse"],
  ["start-xshell",                "Xshell               启动或复用 / Start or reuse"],
  ["terminal-status",             "Status               查看本地版本与桥接 / Check versions"],
  ["export-portable",             "Portable             离线导出独立脚本 / Export scripts"],
];

function menu(version) {
  const keys = choices.map((_, i) => i + 1);
  return Buffer.from([
    "@echo off",
    "setlocal EnableExtensions DisableDelayedExpansion",
    'chcp 65001 >nul',
    "echo.",
    "echo   SecureCRT MCP   v" + version,
    "echo   --------------------------------------------------------------",
    "echo   初次使用 / Set up",
    ...choices.flatMap(([, label], i) => [
      ...(i === 4 ? ["echo.", "echo   日常使用 / Manage"] : []),
      "echo     [" + keys[i] + "]  " + label,
    ]),
    "echo     [0]  退出 / Exit",
    "echo.",
    "echo   只选择已获准且空闲的窗口 / Select authorized idle windows only.",
    "echo.",
    '"%SystemRoot%\\System32\\choice.exe" /C 0' + keys.join("") + ' /N /M "  请选择 / Choose [0-8]  "',
    "if errorlevel " + (keys.length + 2) + " exit /b 2",
    ...keys.slice().reverse().map(k => "if errorlevel " + (k+1) + " goto action" + k),
    "exit /b 0",
    ...choices.flatMap(([name], i) => [
      ":action" + keys[i],
      'if not exist "%~dp0tools\\' + name + '.cmd" goto missing',
      '"%~dp0tools\\' + name + '.cmd"',
      "exit /b 2",
    ]),
    ":missing",
    "echo   缺少文件，请完整解压 / Extract the complete ZIP first.",
    "pause",
    "exit /b 2",
    "",
  ].join("\r\n"), "utf8");
}

function windowsUserFiles(version) {
  const files = Object.entries({
    "export-portable.cmd": entry(
      ["export-portable"],
      "Portable scripts verified. Select the matching JS file from inside your terminal.",
      "Cannot export scripts. Preserve existing files and use a new local folder.",
    ),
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
    "Bridge was not confirmed stopped. Inspect its state; do not retry an unknown result.", true)});
  }
  return [
    { name: "Start.cmd", data: menu(version) },
    ...files.map(({name, data}) => ({name: "tools/" + name, data})),
  ];
}

module.exports = { windowsUserFiles };
