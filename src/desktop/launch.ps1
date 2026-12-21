# Shell execution keeps all inheritable handles from leaking into the GUI.
# Never forward shortcut arguments, a saved session or credentials.
$ErrorActionPreference='Stop'
$target=$env:MCP_START_EXE
$entry=$env:MCP_START_ENTRY
$profileDir=$env:MCP_FRESH_PROFILE
if ($target -notmatch '^[A-Za-z]:\\' -or $target -match '"' -or $entry -match '"' -or $profileDir -match '"') {
    throw 'Invalid terminal launch path'
}
if ((Get-FileHash -Algorithm SHA256 -LiteralPath $entry).Hash -ine $env:MCP_ENTRY_DIGEST) {throw 'Installed entry changed'}
if ((Get-FileHash -Algorithm SHA256 -LiteralPath $target).Hash -ine $env:MCP_EXE_DIGEST) {throw 'Terminal executable changed'}
$start=New-Object System.Diagnostics.ProcessStartInfo
$start.UseShellExecute=$true
$start.FileName=$target
$start.WorkingDirectory=[IO.Path]::GetDirectoryName($target)
if ($env:MCP_START_BACKEND -eq 'securecrt') {
    if ($profileDir) {$start.Arguments='/F "'+$profileDir.TrimEnd('\')+'" '}
    $start.Arguments+='/SCRIPT "'+$entry+'"'
}
$child=[Diagnostics.Process]::Start($start)
if (!$child) {throw 'Terminal launch was not confirmed. Inspect the desktop before any new attempt.'}
[Console]::Write($child.Id)
$child.Dispose()
