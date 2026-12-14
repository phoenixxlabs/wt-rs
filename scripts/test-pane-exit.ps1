# Run as a script in a fresh PowerShell process with the test wt.exe path.
param([Parameter(Mandatory)][string]$image)
$ErrorActionPreference='Stop'
. "$PSScriptRoot\sandbox-window.ps1"
$env:WT_RS_OWN_PROCESS='1'
$base=(New-Item -ItemType Directory (Join-Path $env:TEMP "wt-exit-$([guid]::NewGuid())")).FullName
$env:APPDATA=$base;$env:LOCALAPPDATA=$base
New-Item -ItemType Directory "$base/wt-rs"|Out-Null
[IO.File]::WriteAllText("$base/wt-rs/settings.json",'{"defaultProfile":"Command Prompt","restoreLayout":false,"sessionRecovery":false}')
$p=Start-Process $image -ArgumentList '-- cmd.exe /d /k title one-off' -WindowStyle Hidden -PassThru
$h=[IntPtr]::Zero
function Get-TestChildren {Get-CimInstance Win32_Process -Filter "ParentProcessId=$($p.Id) AND Name='cmd.exe'"}
try{
 for($i=0;$i -lt 80;$i++){
  Start-Sleep -Milliseconds 100
  $h=[LiveKeys]::Window($p.Id,0)
  if($h -ne [IntPtr]::Zero -and [LiveKeys]::Title($h) -match 'one-off'){break}
 }
 if($h -eq [IntPtr]::Zero -or [LiveKeys]::Title($h) -notmatch 'one-off'){throw 'no initial title'}
 $original=Get-TestChildren
 if(@($original).Count -ne 1){throw 'missing test shell'}
 Send-Line $h 'exit -1'
 Start-Sleep -Milliseconds 1200
 if((Get-TestChildren) -or $p.HasExited){throw 'unexpected auto-restart or window closed'}
 'PASS exit -1 kept window without auto-restart'
 [void][LiveKeys]::SendMessage($h,256,13,1)
 [void][LiveKeys]::SendMessage($h,258,13,1)
 [void][LiveKeys]::SendMessage($h,257,13,1)
 Start-Sleep 1
 $new=Get-TestChildren
 if(@($new).Count -ne 1 -or $new.ProcessId -eq $original.ProcessId -or $new.CommandLine -match 'one-off'){throw 'replacement or command replay'}
 Send-Line $h 'title recovery-ok'
 Start-Sleep -Milliseconds 700
 if([LiveKeys]::Title($h) -notmatch 'recovery-ok'){throw 'unresponsive replacement'}
 'PASS Enter started one responsive new profile without replaying the old command'
 Send-Line $h 'exit -1'
 Start-Sleep -Milliseconds 950
 [void][LiveKeys]::SendMessage($h,256,27,1)
 if(!$p.WaitForExit(5000)){throw 'Escape did not dismiss'}
 'PASS Escape dismissed failed shell'
}finally{
 if(!$p.HasExited -and $h -ne [IntPtr]::Zero -and [LiveKeys]::Window($p.Id,0) -eq $h){[void][LiveKeys]::SendMessage($h,16,0,1);[void]$p.WaitForExit(5000)}
}
