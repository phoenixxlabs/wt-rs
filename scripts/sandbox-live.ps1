# Disposable Windows Sandbox only. Run alongside two successive test installers.
param([switch]$SharedProcess)
$ErrorActionPreference='Stop'
if (!(Test-Path C:\WtStressResult\version.txt)){throw 'Expected disposable guest'}
$dest=Join-Path $env:LOCALAPPDATA 'Programs\wt-rs'
if(Test-Path $dest){throw 'Use fresh Sandbox account'}
if(!$SharedProcess){$env:WT_RS_OWN_PROCESS='1'}
. "$PSScriptRoot\sandbox-window.ps1"
function Invoke-TestInstall($n,$arg){
    $exe=Join-Path $env:TEMP "setup$n.exe"
    Copy-Item "$PSScriptRoot\setup$n.exe" $exe
    $process=Start-Process -FilePath $exe -ArgumentList $arg -WindowStyle Hidden -PassThru -Wait -RedirectStandardError C:\WtStressResult\setup-error.log
    if($process.ExitCode){throw "Installer $n exited $($process.ExitCode)"}
    "Installed $(Get-Content $dest\wt-live.version)"
}
function Get-TerminalWindows($processes){
    foreach($proc in $processes){
        for($i=0;$i -lt 3;$i++){
            $hwnd=[LiveKeys]::Window($proc.Id,$i)
            if($hwnd -eq [IntPtr]::Zero){break}
            $hwnd
        }
    }
}
Invoke-TestInstall 1 '--quiet --azure --desktop'
foreach($i in 1,2){
    if($SharedProcess -and $i -eq 2){Start-Sleep -Seconds 2}
    $null=Start-Process "$dest\wt.exe" -ArgumentList "-- cmd.exe /d /k set LIVEID=original$i" -WindowStyle Hidden -PassThru}
Start-Sleep -Seconds 4
$old=@(Get-Process -Name wt)
$expected=if($SharedProcess){1}else{2}
$before=@(Get-TerminalWindows $old)
if($old.Count -ne $expected -or $before.Count -ne 2){throw 'Unexpected process/window count'}
$shells=@(Get-CimInstance Win32_Process -Filter "Name='cmd.exe'"|Where-Object {$_.CommandLine -match 'LIVEID=original\d'}|Sort-Object ProcessId)
"Before wt=$($old.Id) cmd=$($shells.ProcessId)"
if($shells.Count -ne 2){throw 'Expected two distinct live shells'}
foreach($hwnd in $before){Send-Line $hwnd 'echo %LIVEID%>>C:\before.log'}
Start-Sleep -Seconds 1
Get-Content C:\before.log
# Pin a tab name through the context menu. The second shell stays dynamic.
$h=$before[0]
[void][LiveKeys]::SendMessage($h,516,2,20*65536+80)
[void][LiveKeys]::SendMessage($h,517,0,20*65536+80)
Send-Line $h ''
for($k=0;$k -lt 100;$k++){
    [void][LiveKeys]::SendMessage($h,256,8,1)
    [void][LiveKeys]::SendMessage($h,258,8,1)
}
Send-Line $h 'PhoenixxLabs Build'
if([LiveKeys]::Title($h) -ne 'PhoenixxLabs Build'){throw 'Custom name was not set'}
'Pinned PhoenixxLabs Build'
Invoke-TestInstall 2 '--update'
for($i=0;$i -lt 40;$i++){
    Start-Sleep -Milliseconds 500
    $new=@(Get-Process -Name wt|Where-Object {$_.Id -notin $old.Id -and [LiveKeys]::Window($_.Id,0) -ne [IntPtr]::Zero})
    $after=@(Get-TerminalWindows $new)
    if($new.Count -eq $expected -and $after.Count -eq 2){break}
}
foreach($proc in Get-Process -Name wt){"wt=$($proc.Id) window=$([LiveKeys]::Window($proc.Id,0))"}
if($new.Count -ne $expected -or $after.Count -ne 2){throw 'Missing replacement windows'}
$alive=@(Get-Process -Id $shells.ProcessId)
"After wt=$($new.Id) cmd=$($alive.Id)"
foreach($hwnd in $after){Send-Line $hwnd 'echo %LIVEID%>>C:\after.log& title resumed-%LIVEID%'}
Start-Sleep -Seconds 2
Get-Content C:\after.log
if(((Get-Content C:\after.log|Sort-Object) -join ',') -ne 'original1,original2'){throw 'Lost live environment'}
$titles=foreach($hwnd in $after){[LiveKeys]::Title($hwnd)}
$titles
if('PhoenixxLabs Build' -notin $titles -or !($titles -match 'resumed-original[12]')){throw 'Lost custom name or output relay'}
if((& "$dest\wt.exe" --list-sessions | Out-String).Trim()){throw 'An active window appeared as closed after handoff'}
'PASS live update created no duplicate closed sessions'
'PASS custom name overrides a live title change after update'
if(!(Test-Path "$dest\wt-azure.exe") -or !(Test-Path (Join-Path ([Environment]::GetFolderPath('DesktopDirectory','DoNotVerify')) 'wt-rs.lnk'))){throw 'Optional components lost'}
"PASS two windows ($expected UI processes), same shells, input, output, optional components"
foreach($hwnd in $after){Send-Line $hwnd 'exit'}
Start-Sleep -Seconds 4
if(Get-Process -Name wt -ErrorAction SilentlyContinue){throw 'Orphan terminal process'}
'PASS brokers exited'
$closed=@(& "$dest\wt.exe" --list-sessions | Where-Object {$_ -match '^auto-'})
if($closed.Count -ne 2){throw 'Expected one automatic recovery point per closed window'}
'PASS both windows recoverable after shell exit'
