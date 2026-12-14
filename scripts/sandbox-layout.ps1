# Run in a fresh disposable guest with wt.exe and sandbox-window.ps1.
$ErrorActionPreference='Stop'
if(!(Test-Path C:\WtStressResult\version.txt)){throw 'Expected disposable guest'}
. "$PSScriptRoot\sandbox-window.ps1"
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class BarTest {
 [StructLayout(LayoutKind.Sequential)]
 public struct Rect { public int left,top,right,bottom; }
 [DllImport("user32.dll")] public static extern int GetDpiForWindow(IntPtr h);
 [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h,out Rect r);
}
"@
$exe=Join-Path $env:TEMP 'wt.exe'
Copy-Item "$PSScriptRoot\wt.exe" $exe
$env:WT_RS_OWN_PROCESS='1'
$env:WTRS_RECOVERY='0'
$config=Join-Path $env:APPDATA 'wt-rs\settings.json'
if(Test-Path $config){throw 'Use a fresh profile'}
$proc=Start-Process $exe -ArgumentList '--cols 105 -- cmd.exe /d /k set LAYOUT_TEST=preserved' -WindowStyle Hidden -PassThru
Start-Sleep -Seconds 3
$h=[LiveKeys]::Window($proc.Id,0)
$bounds=New-Object BarTest+Rect
if(![BarTest]::GetClientRect($h,[ref]$bounds)){throw 'Missing client window'}
$scale=[BarTest]::GetDpiForWindow($h)/96.0
$shells=@(Get-CimInstance Win32_Process -Filter "Name='cmd.exe'"|Where-Object {$_.CommandLine -match 'LAYOUT_TEST=preserved'})
if($shells.Count -ne 1){throw 'Expected a single test shell'}
"Original shell PID $($shells[0].ProcessId)"
function Invoke-BarClick($right,$y){
    $point=([int]($y*$scale) -shl 16) + $bounds.right - [int]($right*$scale)
    [void][LiveKeys]::SendMessage($h,512,0,$point)
    [void][LiveKeys]::SendMessage($h,513,1,$point)
    [void][LiveKeys]::SendMessage($h,514,0,$point)
}
$edges='top','left','right','bottom'
foreach($index in 1,2,3,0){
    Invoke-BarClick 191 19
    Start-Sleep -Milliseconds 180
    Invoke-BarClick (433-80.5*$index) 107
    $edge=$edges[$index]
    $text=Get-Content -Raw $config
    if($text -notmatch ('"tabPosition"\s*:\s*"'+$edge+'"')){throw "Could not select $edge"}
    "PASS layout saved $edge"
}
Invoke-BarClick 191 19
Invoke-BarClick 174 160
if((Get-Content -Raw $config) -notmatch '"alwaysShowTabs"\s*:\s*false'){throw 'Toggle failed'}
Invoke-BarClick 174 160
if((Get-Content -Raw $config) -notmatch '"alwaysShowTabs"\s*:\s*true'){throw 'Could not show hidden tabs'}
'PASS show and hide one tab'
[void][LiveKeys]::SendMessage($h,256,27,1)
[void][LiveKeys]::SendMessage($h,258,27,1)
[void][LiveKeys]::SendMessage($h,257,27,1)
Send-Line $h 'echo %LAYOUT_TEST%>C:\layout-test.log'
Start-Sleep -Milliseconds 800
if((Get-Content C:\layout-test.log) -ne 'preserved'){throw 'Lost original shell'}
$alive=Get-Process -Id $shells[0].ProcessId
"PASS shell $($alive.Id) still accepts input with its environment"
Send-Line $h 'exit'
if(!$proc.WaitForExit(8000)){throw 'Window did not exit'}
