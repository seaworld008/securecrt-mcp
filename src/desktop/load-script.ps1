# Invoked only for a single explicitly selected idle process or a new Xshell
# instance. No focus changes, global keys, blind clicks or dialog dismissal.
$ErrorActionPreference='Stop'
[Console]::OutputEncoding=New-Object System.Text.UTF8Encoding($false)
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
$null=[Windows.Automation.AutomationElement]::RootElement
Add-Type -AssemblyName UIAutomationClientsideProviders
$provider=[AppDomain]::CurrentDomain.GetAssemblies() | Where-Object {$_.GetName().Name -eq 'UIAutomationClientsideProviders'} | Select-Object -First 1
if ($provider) {[Windows.Automation.ClientSettings]::RegisterClientSideProviderAssembly($provider.GetName())}
$targetPid=[int]$env:MCP_START_PID
$scriptPath=$env:MCP_START_ENTRY
$backend=$env:MCP_START_BACKEND
$root=[Windows.Automation.AutomationElement]::RootElement
$child=[Windows.Automation.TreeScope]::Children
$subtree=[Windows.Automation.TreeScope]::Descendants
function By($property,$value) {
    New-Object Windows.Automation.PropertyCondition($property,$value)
}
$byPid=By ([Windows.Automation.AutomationElement]::ProcessIdProperty) $targetPid
$menuItems=By ([Windows.Automation.AutomationElement]::ControlTypeProperty) ([Windows.Automation.ControlType]::MenuItem)
function Verify-Process {
    $process=Get-Process -Id $targetPid -ErrorAction Stop
    if ($process.Path -ine $env:MCP_START_EXE -or !$process.Path -or
        ($env:MCP_START_BIRTH -and $process.StartTime.ToUniversalTime().Ticks.ToString() -ne $env:MCP_START_BIRTH) -or
        $process.SessionId -ne [Diagnostics.Process]::GetCurrentProcess().SessionId) {
        throw 'Terminal process changed. No input sent.'
    }
    return $process
}
function Check-Entry {
    if ((Get-FileHash -LiteralPath $scriptPath -Algorithm SHA256).Hash -ine $env:MCP_ENTRY_DIGEST) {
        throw 'The installed entry changed during launch. Inspect setup.'
    }
}
function Label($element) {
    ($element.Current.Name -replace '&','' -replace '\([A-Za-z]\)','' -replace '\t.*$','' -replace '[.\u2026]+$','').Trim()
}
function Matching-Item($pattern,[bool]$observeDisabled=$false) {
    $found=@()
    foreach ($window in $root.FindAll($child,$byPid)) {
        if ($window.Current.NativeWindowHandle -ne $handle -and
            $window.Current.ClassName -notmatch '^(#32768|BCGP.*Popup.*|Afx:.*|.*PopupMenu.*|.*ToolStripDropDown.*)$') {continue}
        foreach ($entry in $window.FindAll($subtree,$menuItems)) {
            if ($entry.Current.ProcessId -eq $targetPid -and !$entry.Current.IsOffscreen -and
                ($entry.Current.IsEnabled -or $observeDisabled) -and (Label $entry) -match $pattern) {$found+=$entry}
        }
    }
    if ($found.Count -gt 1) {throw 'More than one matching menu item. Use the native Run Script menu.'}
    if ($found.Count -eq 1) {return $found[0]}
}
function Get-ExpandedSecureCrtRunItem([bool]$observeDisabled=$false) {
    # SecureCRT's classic BCGP menu may remain expanded after a Run Script
    # picker. In that state the Script parent is a Menu and ToolBar, not a
    # MenuItem. Require the entire observed hierarchy in the selected window.
    if ($backend -ne 'securecrt') {return}
    $run=Matching-Item $chain[1] $observeDisabled
    if (!$run) {return}
    $walker=[Windows.Automation.TreeWalker]::ControlViewWalker
    $bar=$walker.GetParent($run)
    if (!$bar -or $bar.Current.ControlType -ne [Windows.Automation.ControlType]::ToolBar -or
        $bar.Current.ClassName -notlike 'BCGPToolBar:*') {return}
    $menu=$walker.GetParent($bar)
    if (!$menu -or $menu.Current.ControlType -ne [Windows.Automation.ControlType]::Menu -or
        $menu.Current.ClassName -notlike 'Afx:*') {return}
    foreach ($part in @($bar,$menu)) {
        if ($part.Current.ProcessId -ne $targetPid -or !$part.Current.IsEnabled -or
            $part.Current.IsOffscreen -or (Label $part) -notmatch $chain[0]) {return}
    }
    $owner=$walker.GetParent($menu)
    if (!$owner -or $owner.Current.NativeWindowHandle -ne $handle -or
        $owner.Current.ProcessId -ne $targetPid -or $owner.Current.ClassName -ne 'VanDyke Software - SecureCRT') {return}
    return $run
}
function Get-ScriptPopup([bool]$observeDisabled=$false) {
    $run=Get-ExpandedSecureCrtRunItem $observeDisabled
    if (!$run) {return}
    $walker=[Windows.Automation.TreeWalker]::ControlViewWalker
    $bar=$walker.GetParent($run)
    $menu=$walker.GetParent($bar)
    if ($bar.Current.NativeWindowHandle -and $menu.Current.NativeWindowHandle) {
        return @{Bar=[IntPtr]$bar.Current.NativeWindowHandle;Menu=[IntPtr]$menu.Current.NativeWindowHandle}
    }
}
function Dialogs {
    $seen=@{}
    $modal=By ([Windows.Automation.AutomationElement]::ClassNameProperty) '#32770'
    foreach ($w in $root.FindAll($child,$byPid)) {
        $candidates=@($w) + @($w.FindAll($subtree,$modal))
        foreach ($candidate in $candidates) {
            $v=$candidate.Current
            if ($v.ProcessId -eq $targetPid -and $v.ClassName -eq '#32770' -and !$v.IsOffscreen -and !$seen[$v.NativeWindowHandle]) {
                $seen[$v.NativeWindowHandle]=$true
                $candidate
            }
        }
    }
}
$deadline=[DateTime]::UtcNow.AddSeconds(8)
do {
    $process=Verify-Process
    $handle=$process.MainWindowHandle
    if ($handle -ne [IntPtr]::Zero) {break}
    Start-Sleep -Milliseconds 120
} while ([DateTime]::UtcNow -lt $deadline)
if ($handle -eq [IntPtr]::Zero -or @(Dialogs).Count) {throw 'Terminal is not ready. Complete any startup or login dialogs first.'}
$openedAt=$process.StartTime
function Guard {
    $p=Verify-Process
    if ($p.StartTime -ne $openedAt) {throw 'Process identity changed.'}
}
Check-Entry
$chain=@('^(Script|Scripts|\u811a\u672c|\u8173\u672c)$','^(Run|Run Script|\u8fd0\u884c(\u811a\u672c)?|\u57f7\u884c(\u8173\u672c)?)$')
if ($backend -eq 'xshell') { $chain=@('^(Tools|\u5de5\u5177)$') + $chain }
$openedScriptMenu=$false
$ownedPopup=$null
for ($i=0;$i -lt $chain.Count;$i++) {
    $deadline=[DateTime]::UtcNow.AddMilliseconds(1000)
    do {
        $item=Matching-Item $chain[$i]
        if ($item) {break}
        Start-Sleep -Milliseconds 120
    } while ([DateTime]::UtcNow -lt $deadline)
    if (!$item -and $i -eq 0 -and $backend -eq 'securecrt') {
        $item=Get-ExpandedSecureCrtRunItem
        if ($item) {$i=1}
    }
    if (!$item) {
        # Some custom-drawn applications expose no UIA menu items at all.
        # Only before any invocation, derive Run Script from the exact executable.
        Guard
        $active=$root.FindAll($child,$byPid)
        $hasMenu=$false
        foreach ($w in $active) {if ($w.FindAll($subtree,$menuItems).Count) {$hasMenu=$true}}
        if ($i -ne 0 -or $hasMenu -or @(Dialogs).Count -or
            ![TerminalMenu]::OpenPicker($backend,$env:MCP_START_EXE,$handle,$targetPid)) {
            throw 'Native script menu unavailable. Use Run Script in the selected terminal.'
        }
        break
    }
    Guard
    if (@(Dialogs).Count) {throw 'An unexpected dialog appeared.'}
    if ($backend -eq 'securecrt') {
        if ($i -eq 0) { $openedScriptMenu=!(Get-ScriptPopup) }
        elseif ($i -eq 1 -and $openedScriptMenu) { $ownedPopup=Get-ScriptPopup }
    }
    $pattern=$null
    if ($i -lt $chain.Count-1 -and $item.TryGetCurrentPattern([Windows.Automation.ExpandCollapsePattern]::Pattern,[ref]$pattern)) {
        $pattern.Expand()
    } else {
        $item.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke()
    }
}
$deadline=[DateTime]::UtcNow.AddSeconds(5)
do {
    $dialogs=@(Dialogs)
    if ($dialogs.Count) {break}
    Start-Sleep -Milliseconds 120
} while ([DateTime]::UtcNow -lt $deadline)
if ($dialogs.Count -ne 1 -or !$dialogs[0].Current.IsEnabled) {throw 'Expected exactly one new script picker.'}
$dialog=$dialogs[0]
$pickerHandle=$dialog.Current.NativeWindowHandle
if (![TerminalMenu]::OwnedBy([IntPtr]$dialog.Current.NativeWindowHandle,$handle)) {throw 'The new dialog is not owned by the selected window.'}
if ($dialog.Current.Name -notmatch '^(Open|Run Script|Select (a )?Script( File)?( to Run)?|Open Script( File)?|\u6253\u5f00|\u958b\u555f|\u8fd0\u884c\u811a\u672c|\u9009\u62e9\u811a\u672c(\u6587\u4ef6)?)$') {
    throw 'The new dialog is not a recognized script picker.'
}
$edits=@($dialog.FindAll($subtree,(By ([Windows.Automation.AutomationElement]::ControlTypeProperty) ([Windows.Automation.ControlType]::Edit))) |
    Where-Object {$_.Current.AutomationId -in @('1148','1001','1152') -and !$_.Current.IsOffscreen -and !$_.Current.IsPassword})
$buttons=@($dialog.FindAll($subtree,(By ([Windows.Automation.AutomationElement]::AutomationIdProperty) '1')) |
    Where-Object {$_.Current.ClassName -eq 'Button' -and !$_.Current.IsOffscreen -and $_.Current.ProcessId -eq $targetPid})
$button=$buttons[0]
if ($edits.Count -ne 1 -or $buttons.Count -ne 1 -or !$button -or
    (Label $button) -notmatch '^(Open|Run|OK|\u6253\u5f00|\u958b\u555f|\u8fd0\u884c|\u786e\u5b9a)$') {throw 'Ambiguous file picker. No path entered.'}
$inputPattern=$edits[0].GetCurrentPattern([Windows.Automation.ValuePattern]::Pattern)
Guard
$inputPattern.SetValue($scriptPath)
if ($inputPattern.Current.Value -cne $scriptPath -or @(Dialogs).Count -ne 1) {throw 'The selected file changed. Check the script path.'}
Check-Entry
Guard
$invoke=$null
if ($button.TryGetCurrentPattern([Windows.Automation.InvokePattern]::Pattern,[ref]$invoke)) {
    $invoke.Invoke()
} elseif (![TerminalMenu]::AcceptPicker($handle,[IntPtr]$dialog.Current.NativeWindowHandle,[IntPtr]$button.Current.NativeWindowHandle,$targetPid)) {
    throw 'Cannot verify the Open button. Inspect the file dialog.'
}
if ($ownedPopup) {
    # Never close an operator's already-expanded menu. Only collapse the
    # exact residual popup observed on this invocation, after the picker left.
    try {
        # InvokePattern is asynchronous on some BCGP versions. The picker
        # can still be in the UIA tree while the application loads its script.
        $until=[DateTime]::UtcNow.AddMilliseconds(1800)
        do {
            Guard
            $pending=@(Dialogs)
            if (!$pending.Count) {
                # While the bridge is running the Run menu item may be
                # disabled. This lookup is for observation only.
                $currentPopup=Get-ScriptPopup $true
                if ($currentPopup -and $currentPopup.Menu -eq $ownedPopup.Menu -and $currentPopup.Bar -eq $ownedPopup.Bar) {
                    $null=[TerminalMenu]::CollapseScriptPopup($handle,$ownedPopup.Menu,$ownedPopup.Bar,$targetPid)
                }
                break
            }
            if ($pending.Count -ne 1 -or $pending[0].Current.NativeWindowHandle -ne $pickerHandle) {break}
            Start-Sleep -Milliseconds 60
        } while ([DateTime]::UtcNow -lt $until)
    } catch {
        # The script invocation was already issued. Do not issue it again
        # or turn asynchronous disappearance into a failed launch.
    }
}
