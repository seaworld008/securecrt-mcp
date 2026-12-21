# Opt-in Windows desktop test, no shell input, no existing profiles or windows.
# Run in a separate PowerShell process. Never close a process without exact
# launch arguments, birth time, executable identity and proof of an empty host.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Binary,
    [Parameter(Mandatory)][string]$Executable,
    [Parameter(Mandatory)][string]$ExecutableSha256,
    [Parameter(Mandatory)][string]$ReportFile,
    [switch]$ConfirmedIsolated
)
$ErrorActionPreference='Stop'
if (!$ConfirmedIsolated -or (Test-Path -LiteralPath $ReportFile)) {throw 'Explicit isolation and new report path required'}
$Binary=(Resolve-Path -LiteralPath $Binary).Path
$Executable=(Resolve-Path -LiteralPath $Executable).Path
$ReportFile=[IO.Path]::GetFullPath($ReportFile)
if ([IO.Path]::GetFileName($Executable) -ine 'SecureCRT.exe' -or
    (Get-FileHash -LiteralPath $Executable).Hash -ine $ExecutableSha256) {throw 'Selected executable changed'}
$base=(Resolve-Path -LiteralPath ([IO.Path]::GetTempPath())).Path.TrimEnd('\')
$leaf='securecrt-clean-'+[Guid]::NewGuid().ToString('N')
$root=(New-Item -ItemType Directory -Path (Join-Path $base $leaf)).FullName
$profileDir=Join-Path $root 'new-profile'
$env:SECURECRT_MCP_HOME=Join-Path $root 'app'
$env:CODEX_HOME=Join-Path $root 'codex'
$env:SECURECRT_MCP_SHORTCUTS=$null
$env:SECURECRT_MCP_XSHELL_SCRIPTS=$null
$env:SECURECRT_MCP_SECURECRT_SCRIPTS=$null
$env:SECURECRT_MCP_SECURECRT_EXE=$null
$env:SECURECRT_MCP_XSHELL_EXE=$null
$entry=Join-Path $env:SECURECRT_MCP_HOME 'mcp-securecrt.js'
$r=[ordered]@{scope='real Windows CLI and SecureCRT /F, empty disposable profile'
    started=[DateTime]::UtcNow.ToString('o');binary_sha256=(Get-FileHash -LiteralPath $Binary).Hash.ToLowerInvariant()
    state='running';phase='install';verified_empty=0;normal_stops=0;input=0;normal_exit=$false}
function Save-DesktopReport {
    [IO.File]::WriteAllText($ReportFile,($r|ConvertTo-Json),[Text.UTF8Encoding]::new($false))
}
function Invoke-LabCli([string[]]$ToolArgs) {
    $text=& $Binary @ToolArgs 2> (Join-Path $root ('cli-'+$r.phase+'.log'))
    if ($LASTEXITCODE -ne 0) {throw 'CLI did not confirm the requested state'}
    return ($text | ConvertFrom-Json)
}
function Get-VerifiedLabProcess {
    $meta=Get-CimInstance Win32_Process -Filter "ProcessId=$subject"
    $process=Get-Process -Id $subject -ErrorAction Stop
    if (!$meta -or !$meta.CommandLine.Contains($profileDir) -or !$meta.CommandLine.Contains($entry) -or
        $process.Path -ine $Executable -or $process.StartTime.ToUniversalTime() -lt $earliest -or
        ($birth -and $birth -ne $process.StartTime.Ticks) -or
        $process.SessionId -ne [Diagnostics.Process]::GetCurrentProcess().SessionId) {throw 'Lab process identity changed'}
    return $process
}
function Confirm-EmptyInstance($Result) {
    if ($Result.state -ne 'started' -or $Result.remote_input -ne $false -or $Result.hosts.Count -ne 1) {
        throw 'Expected a single newly loaded bridge'
    }
    $item=$Result.hosts[0]
    if ($item.pid -ne $subject -or !$item.current -or $item.active_captures -ne 0 -or $item.unresolved -ne 0) {
        throw 'Lab host is not idle or is not the matched bridge'
    }
    $null=Get-VerifiedLabProcess
    $listing=Invoke-LabCli @('sessions')
    if ($listing.sessions.Count -ne 0 -or $listing.discovery.instances.Count -ne 1 -or
        $listing.discovery.instances[0] -ne $item.instance -or $listing.discovery.errors.Count) {throw 'Lab is not empty'}
    $r.verified_empty++
    return $item.instance
}
function Stop-LabBridge([string]$Instance) {
    $null=Get-VerifiedLabProcess
    $stop=Invoke-LabCli @('stop-native-host','--backend','securecrt','--instance',$Instance,'--confirmed-idle')
    if (!$stop.stopped -or $stop.sent -or !$stop.ssh_connections_preserved) {throw 'Stop not confirmed'}
    $r.normal_stops++
}
try {
    Save-DesktopReport
    $null=& $Binary install
    if ($LASTEXITCODE -ne 0) {throw 'Isolated install failed'}
    $r.phase='cold-start'
    $earliest=[DateTime]::UtcNow.AddSeconds(-1)
    $start=Invoke-LabCli @('start','--backend','securecrt','--executable',$Executable,'--fresh-profile',$profileDir)
    $subject=[int]$start.hosts[0].pid
    if($subject -le 0){throw 'Missing new process ID'}
    $birth=(Get-VerifiedLabProcess).StartTime.Ticks
    $first=Confirm-EmptyInstance $start
    $r.phase='first-stop'
    Stop-LabBridge $first
    Save-DesktopReport
    $r.phase='menu-reload'
    $null=Get-VerifiedLabProcess
    $reload=Invoke-LabCli @('start','--backend','securecrt','--pid',"$subject",'--executable',$Executable,'--confirmed-idle')
    $second=Confirm-EmptyInstance $reload
    if ($second -eq $first) {throw 'Expected a fresh generation'}
    $r.phase='second-stop'
    Stop-LabBridge $second
    $r.phase='normal-close'
    Start-Sleep -Milliseconds 750
    $process=Get-VerifiedLabProcess
    if (!$process.CloseMainWindow() -or !$process.WaitForExit(12000)) {throw 'Lab close not confirmed'}
    $r.normal_exit=$true
    $r.state='passed'
} catch {
    $r.state='failed'
    $r.failure_line=$_.InvocationInfo.ScriptLineNumber
    Write-Warning "Desktop lab retained at $root"
    throw
} finally {
    $r.finished=[DateTime]::UtcNow.ToString('o')
    Save-DesktopReport
    if ($r.state -eq 'passed') {
        $target=(Resolve-Path -LiteralPath $root).Path
        if ([IO.Path]::GetDirectoryName($target) -ne $base -or [IO.Path]::GetFileName($target) -ne $leaf -or
            ((Get-Item -LiteralPath $target).Attributes -band [IO.FileAttributes]::ReparsePoint)) {throw 'Unexpected lab root'}
        Remove-Item -LiteralPath $target -Recurse -Force
    }
}
$r | ConvertTo-Json -Compress
