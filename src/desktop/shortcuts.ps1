# This is a post-install convenience. Managed files stay usable without links.
$ErrorActionPreference='Stop'
$directory=$env:MCP_SHORTCUT_ROOT
$base=$env:MCP_SHORTCUT_APP
if (!$directory) {
    $homePath=[Environment]::GetFolderPath('UserProfile')
    if (!$homePath -or $env:USERPROFILE -ine $homePath -or $base -ine (Join-Path $homePath '.securecrt-mcp')) {return}
    $programs=[Environment]::GetFolderPath('Programs')
    if (!$programs -or !$programs.StartsWith($homePath+'\',[StringComparison]::OrdinalIgnoreCase)) {return}
    $directory=Join-Path $programs 'SecureCRT MCP'
}
if ($directory -notmatch '^[A-Za-z]:\\') {throw 'Choose a local shortcuts directory'}
[IO.Directory]::CreateDirectory($directory) | Out-Null
if ((Get-Item -LiteralPath $directory).Attributes -band [IO.FileAttributes]::ReparsePoint) {throw 'Linked shortcut directory refused'}
$shell=New-Object -ComObject WScript.Shell
$items=@{
    'Start SecureCRT MCP'='start-securecrt.cmd'
    'Start Xshell MCP'='start-xshell.cmd'
    'MCP Terminal Status'='terminal-status.cmd'
    'Check MCP Updates'='check-update.cmd'
    'Update SecureCRT MCP'='update.cmd'
}
foreach ($label in $items.Keys) {
    $destination=Join-Path $directory ($label+'.lnk')
    $target=Join-Path $base $items[$label]
    if (!(Test-Path -LiteralPath $target -PathType Leaf)) {throw 'Managed launcher missing'}
    if (Test-Path -LiteralPath $destination) {
        if ((Get-Item -LiteralPath $destination).Attributes -band [IO.FileAttributes]::ReparsePoint) {throw 'Linked shortcut refused'}
        $old=$shell.CreateShortcut($destination)
        if ($old.TargetPath -ine $target -or $old.Arguments) {throw 'Unrelated existing shortcut preserved'}
        continue
    }
    $link=$shell.CreateShortcut($destination)
    $link.TargetPath=$target
    $link.Description=$label
    $link.WorkingDirectory=$base
    $link.Save()
}
[Console]::Write('shortcuts=ready')
