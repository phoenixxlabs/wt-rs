# Use only in a fresh disposable Windows Sandbox. The crash test kills only its own guest process.
$ErrorActionPreference='Stop'
if(!(Test-Path C:\WtStressResult\version.txt)){throw 'Expected disposable guest'}
. "$PSScriptRoot\sandbox-window.ps1"
$env:WT_RS_OWN_PROCESS='1'
$exe=Join-Path $env:TEMP 'wt.exe'
Copy-Item "$PSScriptRoot\wt.exe" $exe
$store=Join-Path $env:LOCALAPPDATA 'wt-rs\recovery'
if(Test-Path $store){throw 'Use a fresh Sandbox profile'}
function Assert-Recovery([bool]$condition,$label){
    if(!$condition){throw $label}
    "PASS $label"
}
function Start-TestTerminal($options){
    $proc=Start-Process -FilePath $exe -ArgumentList $options -PassThru -WindowStyle Hidden
    for($i=0;$i -lt 80;$i++){
        Start-Sleep -Milliseconds 100
        $script:h=[LiveKeys]::Window($proc.Id,0)
        if($script:h -ne [IntPtr]::Zero){Start-Sleep -Milliseconds 1000;return $proc}
    }
    throw 'No test window'
}
function Select-SessionAction($action,$x=280){
    [void][LiveKeys]::SendMessage($h,513,1,20*65536+$x)
    [void][LiveKeys]::SendMessage($h,514,0,20*65536+$x)
    foreach($key in 35,38,38){[void][LiveKeys]::SendMessage($h,256,$key,1)}
    Send-Line $h ''
    Send-Line $h $action
}
function Close-TestTerminal($proc){
    [void][LiveKeys]::SendMessage($h,16,0,0)
    if(!$proc.WaitForExit(8000)){throw 'Terminal did not close'}
}
function Get-Sessions { (& $exe --list-sessions | Out-String).Trim() }
$first=Start-TestTerminal '-p "Command Prompt" -d C:\Windows -- cmd.exe /d /k echo once>>C:\launch.log'
[void][LiveKeys]::SendMessage($h,516,2,20*65536+80)
[void][LiveKeys]::SendMessage($h,517,0,20*65536+80)
Send-Line $h ''
for($i=0;$i -lt 100;$i++){
    [void][LiveKeys]::SendMessage($h,256,8,1)
    [void][LiveKeys]::SendMessage($h,258,8,1)
}
Send-Line $h 'PhoenixxLabs Build'
Start-Sleep -Seconds 2
Assert-Recovery ([LiveKeys]::Title($h) -eq 'PhoenixxLabs Build') 'Pinned a custom name in the guest'
Assert-Recovery ((Get-Sessions) -eq '' -and @(Get-ChildItem $store -Filter '*.wrs').Count -eq 1) 'Active window excluded from list'
Select-SessionAction 'Save this session'
Send-Line $h 'review'
$named=Join-Path $store 'point-review.wrs'
Assert-Recovery ((Test-Path $named) -and ((Get-Sessions) -match 'review.*PhoenixxLabs Build')) 'Named save from Sessions menu'
$hash=(Get-FileHash $named).Hash
Select-SessionAction 'Save this session'
Send-Line $h 'REVIEW'
Assert-Recovery ((Get-FileHash $named).Hash -eq $hash) 'Duplicate name cannot replace the original'
$first.Kill()
$first.WaitForExit()
Start-Sleep -Seconds 1
Assert-Recovery ((Get-Sessions) -match 'auto-[0-9a-f]+.*PhoenixxLabs Build') 'Crash releases the live marker and exposes the last checkpoint'
$second=Start-TestTerminal '--restore'
Assert-Recovery ([LiveKeys]::Title($h) -eq 'PhoenixxLabs Build') 'Resume last closed window restores the custom name'
Send-Line $h 'cd>C:\restored.log'
Start-Sleep -Milliseconds 800
Assert-Recovery (((Get-Content C:\restored.log).TrimEnd('\')) -eq 'C:\Windows') 'Restored Command Prompt accepts input in the saved directory'
Assert-Recovery (@(Get-Content C:\launch.log).Count -eq 1) 'Original startup command was never replayed'
Close-TestTerminal $second
Assert-Recovery (@(Get-ChildItem $store -Filter '*.wrs').Count -eq 3) 'Normal exit retained both closed windows and the named save'
$third=Start-TestTerminal '--restore REVIEW'
Assert-Recovery ([LiveKeys]::Title($h) -eq 'PhoenixxLabs Build') 'Named resume works case insensitively'
Select-SessionAction 'Disable automatic recovery'
Close-TestTerminal $third
Assert-Recovery (@(Get-ChildItem $store -Filter '*.wrs').Count -eq 3) 'Per-window opt-out discards its point'
$env:WTRS_RECOVERY='0'
$private=Start-TestTerminal '-p "Command Prompt"'
Close-TestTerminal $private
Assert-Recovery (@(Get-ChildItem $store -Filter '*.wrs').Count -eq 3) 'Environment opt-out creates no checkpoint'

# With automatic checkpoints disabled, explicit saves and restores are still available.
$original=Start-TestTerminal '-p "Command Prompt"'
Send-Line $h 'set WT_ORIGINAL=still-here'
Send-Line $h 'title original-shell'
Start-Sleep -Milliseconds 500
Select-SessionAction 'review'
Start-Sleep -Seconds 1
Assert-Recovery ([LiveKeys]::Title($h) -eq 'PhoenixxLabs Build') 'In-window restore selects the saved tab'
Select-SessionAction 'Undo last restore' 500
Send-Line $h ''
Start-Sleep -Milliseconds 500
Send-Line $h 'echo %WT_ORIGINAL%>C:\undo.log'
Start-Sleep -Milliseconds 800
Assert-Recovery ((Get-Content C:\undo.log) -eq 'still-here') 'Confirmed undo leaves the original shell running with its environment'
Select-SessionAction 'Delete a saved session'
Send-Line $h 'review'
Send-Line $h ''
Assert-Recovery (!(Test-Path $named) -and @(Get-ChildItem $store -Filter '*.wrs').Count -eq 2) 'Confirmed deletion removes only the selected named save'
Close-TestTerminal $original

# Explicit startup preference, with a different default shell.
$env:WTRS_RECOVERY='1'
$settings=Join-Path $env:APPDATA 'wt-rs\settings.json'
Set-Content -LiteralPath $settings -Encoding ascii -Value '{"restoreLayout":true}'
$auto=Start-TestTerminal '--cols 95'
Assert-Recovery ([LiveKeys]::Title($h) -eq 'PhoenixxLabs Build') 'Restore tabs on launch uses the latest closed checkpoint'
Close-TestTerminal $auto
Set-Content -LiteralPath $settings -Encoding ascii -Value '{"restoreLayout":false,"sessionRecovery":false}'
$count=@(Get-ChildItem $store -Filter '*.wrs').Count
$fresh=Start-TestTerminal '--cols 95'
Assert-Recovery ([LiveKeys]::Title($h) -ne 'PhoenixxLabs Build') 'Normal launch can stay fresh'
Close-TestTerminal $fresh
Assert-Recovery (@(Get-ChildItem $store -Filter '*.wrs').Count -eq $count) 'Settings opt-out prevents automatic writes'
