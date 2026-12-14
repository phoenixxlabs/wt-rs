# Disposable loopback listener. No SSH server, authentication or remote account is used.
param([Parameter(Mandatory)][string]$image,[ValidateSet(0,1)][int]$native=1,[switch]$TabOnly)
$ErrorActionPreference='Stop'
. "$PSScriptRoot/sandbox-window.ps1"
$base=(New-Item -ItemType Directory (Join-Path $env:TEMP "wt-closed-$([guid]::NewGuid())")).FullName
$env:APPDATA=$base;$env:LOCALAPPDATA=$base;$env:WT_RS_OWN_PROCESS=$null;$env:WT_RS_NATIVE_CONSOLE="$native"
New-Item -ItemType Directory "$base/wt-rs"|Out-Null
[IO.File]::WriteAllText("$base/wt-rs/settings.json",'{"defaultProfile":"Command Prompt","sessionRecovery":true,"restoreLayout":true,"actions":[{"command":"newTab","keys":"f8"},{"command":"closePane","keys":"f9"}]}')
$listener=[Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback,0)
$listener.Start()
$port=$listener.LocalEndpoint.Port
$accept=$listener.AcceptTcpClientAsync()
Copy-Item -LiteralPath $image -Destination "$base/wt.exe"
$p=Start-Process "$base/wt.exe" -ArgumentList '-- cmd.exe /d /q /k title local-probe' -PassThru -WindowStyle Hidden
$h=[IntPtr]::Zero
try{
 for($i=0;$i -lt 60;$i++){Start-Sleep -Milliseconds 100;$h=[LiveKeys]::Window($p.Id,0);if($h -ne [IntPtr]::Zero -and [LiveKeys]::Title($h) -match 'local-probe'){break}}
 if($h -eq [IntPtr]::Zero){throw 'No test window'}
 if($TabOnly){
  $survivor=Get-CimInstance Win32_Process -Filter "ParentProcessId=$($p.Id) AND Name='cmd.exe'"
  [void][LiveKeys]::SendMessage($h,256,119,1);[void][LiveKeys]::SendMessage($h,257,119,1)
  Start-Sleep -Milliseconds 800
  if(@(Get-CimInstance Win32_Process -Filter "ParentProcessId=$($p.Id) AND Name='cmd.exe'").Count -ne 2){throw 'Missing second shell'}
 }
 Send-Line $h "  $env:SystemRoot\System32\OpenSSH\ssh.exe -F none -o BatchMode=yes -o ConnectTimeout=25 -p $port 127.0.0.1"
 if(!$accept.Wait(6000)){throw 'Did not connect to the loopback listener'}
 $peer=$accept.Result
 $stream=$peer.GetStream();$stream.ReadTimeout=4000
 $buf=New-Object byte[] 256
 $len=$stream.Read($buf,0,$buf.Length)
 if([Text.Encoding]::ASCII.GetString($buf,0,$len) -notmatch '^SSH-'){throw 'No client banner'}
 $client=Get-CimInstance Win32_Process -Filter "Name='ssh.exe'"|Where-Object {$_.CommandLine -like "*-p $port 127.0.0.1*"}
 if(@($client).Count -ne 1){throw 'Missing SSH test client'}
 if($TabOnly){
  [void][LiveKeys]::SendMessage($h,256,120,1)
 }else{
  [void][LiveKeys]::SendMessage($h,16,0,0)
  if(!$p.WaitForExit(4500)){throw 'Window did not close'}
 }
 $closed=$false
 try{$closed=$stream.Read($buf,0,$buf.Length) -eq 0}catch{if($_.Exception.GetBaseException().SocketErrorCode -eq 'ConnectionReset'){$closed=$true}else{throw}}
 Start-Sleep -Milliseconds 250
 if(!$closed -or (Get-Process -Id $client.ProcessId -ErrorAction SilentlyContinue)){throw 'SSH stayed alive'}
 if($TabOnly){
  if($p.HasExited -or !(Get-Process -Id $survivor.ProcessId -ErrorAction SilentlyContinue)){throw 'Original shell vanished'}
  $history=@(Get-ChildItem "$base/wt-rs/recovery" -Filter "point-tab.*.wrs")
  if($history.Count -ne 1){throw 'Missing history'}
  $id=$history[0].BaseName.Substring(6)
  $q=Start-Process "$base/wt.exe" -ArgumentList "--restore-here $id" -PassThru -WindowStyle Hidden
  if(!$q.WaitForExit(4000)){throw 'Restore was not forwarded'}
  Start-Sleep -Milliseconds 850
  if(@(Get-CimInstance Win32_Process -Filter "ParentProcessId=$($p.Id) AND Name='cmd.exe'").Count -ne 2 -or $listener.Pending()){throw 'Restore did not open just a shell'}
  "PASS native=$native other shell survived and restoring the closed tab did not reconnect"
 }
 "PASS native=$native tabOnly=$TabOnly SSH client exited and loopback socket disconnected on close"
}finally{
 if($peer){$peer.Dispose()}
 $listener.Stop()
 if(!$p.HasExited -and $h -ne [IntPtr]::Zero -and [LiveKeys]::Window($p.Id,0) -eq $h){[void][LiveKeys]::SendMessage($h,16,0,1)}
}
