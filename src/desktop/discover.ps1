# Only read application locations and product metadata. Never inspect session files.
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false)
$results = New-Object 'System.Collections.Generic.List[object]'
$seen = @{}
# A normal desktop cannot automate an elevated terminal. Diagnose it with
# query-only access. Never use this hint as an executable or input target.
function Test-ElevatedTerminal([int]$processId) {
    try {
        if (-not ('McpProcessLevel' -as [type])) {
            Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class McpProcessLevel {
    [DllImport("kernel32.dll")] static extern IntPtr OpenProcess(uint access,bool inherit,int pid);
    [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr handle);
    [DllImport("advapi32.dll")] static extern bool OpenProcessToken(IntPtr proc,uint access,out IntPtr token);
    [DllImport("advapi32.dll")] static extern bool GetTokenInformation(IntPtr token,int kind,out uint value,int size,out int count);
    public static bool? IsElevated(int pid){
        var proc=OpenProcess(0x1000,false,pid);
        if(proc==IntPtr.Zero)return null;
        try {
            IntPtr token;
            if(!OpenProcessToken(proc,8,out token))return null;
            try {
                uint level;int n;
                if(!GetTokenInformation(token,20,out level,4,out n) || n!=4)return null;
                return level!=0;
            }finally{CloseHandle(token);}
        }finally{CloseHandle(proc);}
    }
}
'@
        }
        $client = [McpProcessLevel]::IsElevated($PID)
        $hostLevel = [McpProcessLevel]::IsElevated($processId)
        if ($null -eq $client -or $null -eq $hostLevel) { return $null }
        return (!$client -and $hostLevel)
    } catch {return $null}
}
function Add-Terminal([string]$backend,[string]$file,[string]$source,[int]$processId=0) {
    if (!$file) { return }
    try {
        $file = [Environment]::ExpandEnvironmentVariables($file.Trim('"'))
        if ($file -notmatch '^[A-Za-z]:\\' -or [IO.Path]::GetFileName($file) -ine "$backend.exe") { return }
        $item = Get-Item -LiteralPath $file -ErrorAction Stop
        if ($item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) { return }
        $key = "$processId|" + $item.FullName
        if ($seen.ContainsKey($key)) { return }
        $v = $item.VersionInfo
        $vendor = if ($backend -eq 'securecrt') {'VanDyke'} else {'NetSarang'}
        if ($v.CompanyName -notlike "*$vendor*" -or $v.ProductName -notlike "$backend*") { return }
        $trusted=$false
        try {
            $signature = Get-AuthenticodeSignature -LiteralPath $item.FullName
            $trusted = $signature.Status -eq 'Valid' -and $signature.SignerCertificate.Subject -like "*$vendor*"
        } catch { $trusted=$false }
        $birth=''; $title=''
        if ($processId) {
            $found=Get-Process -Id $processId -ErrorAction Stop
            if ($found.Path -ine $item.FullName) {return}
            $birth=$found.StartTime.ToUniversalTime().Ticks.ToString()
            if ($env:MCP_FIND_TITLES -eq '1') { $title=$found.MainWindowTitle }
        }
        $seen[$key]=$true
        $results.Add([ordered]@{
            backend=$backend; path=$item.FullName; source=$source; pid=$processId; birth=$birth; title=$title
            version=($v.ProductVersion -replace ',\s*','.'); trusted=[bool]$trusted
            digest=(Get-FileHash -Algorithm SHA256 -LiteralPath $item.FullName).Hash
        })
    } catch { return }
}
foreach ($backend in @('securecrt','xshell')) {
    if ($env:MCP_FIND_BACKEND -and $env:MCP_FIND_BACKEND -ne $backend) { continue }
    $name = if ($backend -eq 'securecrt') {'SecureCRT'} else {'Xshell'}
    if ($McpDiagnosticOnly) {
        # Never read titles, command lines, saved profiles or executable paths for MCP diagnostics.
        $session=[Diagnostics.Process]::GetCurrentProcess().SessionId
        foreach ($proc in @(Get-Process -Name $name -ErrorAction SilentlyContinue)) {
            if ($proc.SessionId -ne $session) {continue}
            $results.Add([ordered]@{backend=$backend;pid=$proc.Id;elevated_above_client=(Test-ElevatedTerminal $proc.Id)})
        }
        continue
    }
    $explicitPath=if ($backend -eq 'securecrt') {$env:SECURECRT_MCP_SECURECRT_EXE} else {$env:SECURECRT_MCP_XSHELL_EXE}
    if ($env:MCP_FIND_PATH) {$explicitPath=$env:MCP_FIND_PATH}
    if ($explicitPath) { Add-Terminal $backend $explicitPath 'explicit' }
    if ($explicitPath -and $env:MCP_FIND_FRESH -eq '1') { continue }
    $session=[Diagnostics.Process]::GetCurrentProcess().SessionId
    foreach ($proc in @(Get-Process -Name $name -ErrorAction SilentlyContinue)) {
        if ($proc.SessionId -ne $session) {continue}
        if ($proc.Path) { Add-Terminal $backend $proc.Path 'running' $proc.Id }
        if (!$proc.Path -or !$seen.ContainsKey("$($proc.Id)|" + $proc.Path)) {
            $kind=if (Test-ElevatedTerminal $proc.Id) {'elevated_process'} else {'unverified_process'}
            $results.Add([ordered]@{backend=$backend;path='';source=$kind;pid=$proc.Id;version='';trusted=$false})
        }
    }
    if ($explicitPath) { continue }
    foreach ($hive in @('HKCU:\Software','HKLM:\Software','HKLM:\Software\WOW6432Node')) {
        $key = Get-Item -LiteralPath "$hive\Microsoft\Windows\CurrentVersion\App Paths\$name.exe" -ErrorAction SilentlyContinue
        if ($key) { Add-Terminal $backend $key.GetValue('') 'app_paths' }
        $apps=Get-ItemProperty -Path "$hive\Microsoft\Windows\CurrentVersion\Uninstall\*" -Name DisplayName,InstallLocation -ErrorAction SilentlyContinue
        foreach ($app in $apps) {
            if ($app.DisplayName -like "*$name*" -and $app.InstallLocation) {
                Add-Terminal $backend ([IO.Path]::Combine($app.InstallLocation, "$name.exe")) 'installed'
            }
        }
    }
    $pf86=[Environment]::GetEnvironmentVariable('ProgramFiles(x86)')
    foreach ($base in @($env:ProgramFiles,$pf86,$env:ProgramW6432,"$env:LOCALAPPDATA\Programs",$env:MCP_BUNDLE_DIR)) {
        if (!$base -or $base -notmatch '^[A-Za-z]:\\') { continue }
        Add-Terminal $backend "$base\$name.exe" 'portable'
        Add-Terminal $backend "$base\$name\$name.exe" 'portable'
        if ($backend -eq 'securecrt') {
            Add-Terminal $backend "$base\VanDyke Software\SecureCRT\SecureCRT.exe" 'standard'
            Add-Terminal $backend "$base\SecureCRT\App\Clients\SecureCRT.exe" 'portable'
        } else {
            foreach ($ver in 12..5) { Add-Terminal $backend "$base\NetSarang\Xshell $ver\Xshell.exe" 'standard' }
        }
    }
    # Bounded portable layouts on local fixed disks, no recursive drive scan.
    foreach ($drive in [IO.DriveInfo]::GetDrives()) {
        if ($drive.DriveType -ne 'Fixed' -or !$drive.IsReady) {continue}
        $letter=$drive.RootDirectory.FullName
        foreach ($mask in @("Apps\$name*\$name.exe","Apps\$name*\$name\App\Clients\$name.exe","PortableApps\$name*\App\Clients\$name.exe")) {
            foreach ($item in @(Get-ChildItem -Path ($letter+$mask) -File -ErrorAction SilentlyContinue)) {
                Add-Terminal $backend $item.FullName 'portable'
            }
        }
    }
    # Resolve only named application links, never command-line arguments.
    $shell=New-Object -ComObject WScript.Shell
    foreach ($location in @('Desktop','AllUsersDesktop','Programs','AllUsersPrograms')) {
        $folder=$shell.SpecialFolders.Item($location)
        if (!$folder -or $folder -notmatch '^[A-Za-z]:\\') {continue}
        $patterns=@("$name*.lnk")
        if ($location -like '*Programs') { $patterns+=@("*\$name*.lnk","*\*\$name*.lnk") }
        foreach ($pattern in $patterns) {
            foreach ($link in @(Get-ChildItem -Path (Join-Path $folder $pattern) -File -ErrorAction SilentlyContinue)) {
                try { Add-Terminal $backend ($shell.CreateShortcut($link.FullName).TargetPath) 'shortcut' } catch {}
            }
        }
    }
}
[Console]::Write((ConvertTo-Json -InputObject $results.ToArray() -Compress -Depth 4))
