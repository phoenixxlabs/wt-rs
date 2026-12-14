# Disposable Windows Sandbox only. Run from the mapped input folder.
$ErrorActionPreference = 'Stop'
if ($env:COMPUTERNAME -ne 'SANDBOX' -and !(Test-Path 'C:\WtStressResult\version.txt')) { throw 'Expected the disposable Sandbox guest.' }
$dest = Join-Path $env:LOCALAPPDATA 'Programs\wt-rs'
$key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\PhoenixxLabs.wt-rs'
$desktop = Join-Path ([Environment]::GetFolderPath('DesktopDirectory','DoNotVerify')) 'wt-rs.lnk'
$menu = Join-Path ([Environment]::GetFolderPath('Programs','DoNotVerify')) 'wt-rs.lnk'
$resume = Join-Path ([Environment]::GetFolderPath('Programs','DoNotVerify')) 'Resume wt-rs.lnk'
$config = Join-Path $env:APPDATA 'wt-rs'
if ((Test-Path $dest) -or (Test-Path $key) -or (Test-Path $menu) -or (Test-Path $resume) -or (Test-Path $desktop)) { throw 'Use a fresh Sandbox account.' }
$source = Join-Path $env:TEMP ('setup-' + [guid]::NewGuid() + '.exe')
Copy-Item "$PSScriptRoot\wt-rs-setup.exe" $source
function Invoke-SetupTest([string]$Options,[int]$Expected=0) {
    $p = Start-Process -FilePath $source -ArgumentList $Options -PassThru -WindowStyle Hidden -RedirectStandardError 'C:\WtStressResult\setup-error.txt'
    $null = $p.Handle
    if (!$p.WaitForExit(45000)) { throw 'Setup timeout' }
    if ($p.ExitCode -ne $Expected) { throw "Setup $Options exited $($p.ExitCode)" }
}
function Assert-Setup([bool]$Ok,[string]$Label) {
    if (!$Ok) { throw $Label }
    Write-Output "PASS $Label"
}
Invoke-SetupTest '--preview C:\WtStressResult\preview.png'
Assert-Setup (Test-Path 'C:\WtStressResult\preview.png') 'WPF setup window renders'
Invoke-SetupTest '--quiet'
Assert-Setup ((Test-Path "$dest\wt.exe") -and (Test-Path $menu) -and !(Test-Path $desktop) -and !(Test-Path "$dest\wt-azure.exe")) 'Base install, Start shortcut, no optional components'
Assert-Setup ((Get-ItemProperty $key).InstallLocation -eq $dest) 'Windows Installed apps entry'
New-Item -ItemType Directory -Force $config | Out-Null
$resumeLink=(New-Object -ComObject WScript.Shell).CreateShortcut($resume)
Assert-Setup ($resumeLink.TargetPath -eq "$dest\wt.exe" -and $resumeLink.Arguments -eq '--restore') 'Resume shortcut requests session restoration'
$sentinel = Join-Path $config ('keep-' + [guid]::NewGuid() + '.txt')
Set-Content -LiteralPath $sentinel -Value 'preserve'
$unknown = Join-Path $dest 'keep-user-file.txt'
Set-Content -LiteralPath $unknown -Value 'untouched'
$lock = [IO.File]::OpenRead("$dest\wt.exe")
try { Invoke-SetupTest '--quiet --azure' 1 } finally { $lock.Dispose() }
Assert-Setup (!(Test-Path "$dest\wt-azure.exe") -and (Test-Path "$dest\wt.exe")) 'Busy executable leaves installation intact'
$oldPath = [Environment]::GetEnvironmentVariable('Path','User')
Invoke-SetupTest '--quiet --desktop --azure'
Assert-Setup ((Test-Path $desktop) -and (Test-Path "$dest\wt-azure.exe")) 'Upgrade with desktop and Azure'
$env:Path = $env:Path + ';' + [Environment]::GetEnvironmentVariable('Path','User')
foreach ($exe in 'azure.exe','azure-rs.exe','wt-azure.exe') {
    Assert-Setup (((Get-Command $exe).Source -eq "$dest\bin\$exe") -and ((& $exe --help) -match 'install-cli')) "Command $exe resolves"
}
$profiles = & "$dest\wt.exe" --list-profiles | Out-String
Assert-Setup (([regex]::Matches($profiles,'Azure Cloud Shell')).Count -eq 1) 'Azure Cloud Shell profile available once'
Invoke-SetupTest '--quiet --desktop --azure'
Assert-Setup (([Environment]::GetEnvironmentVariable('Path','User').Split(';') -eq "$dest\bin").Count -eq 1) 'Azure repair avoids duplicate PATH entries'
$lock = [IO.File]::OpenRead("$dest\README.md")
try { Invoke-SetupTest '--quiet' 1 } finally { $lock.Dispose() }
Assert-Setup ((Test-Path "$dest\wt-azure.exe") -and (Test-Path "$dest\wt.exe") -and (Test-Path $desktop)) 'Rollback after mid-update failure'
Invoke-SetupTest '--quiet'
Assert-Setup (!(Test-Path $desktop) -and !(Test-Path "$dest\wt-azure.exe")) 'Remove optional components'
Assert-Setup (([string][Environment]::GetEnvironmentVariable('Path','User') -ceq [string]$oldPath) -and !(Test-Path "$dest\bin\azure.exe")) 'Original user PATH restored'
Assert-Setup (((& "$dest\wt.exe" --list-profiles | Out-String) -notmatch 'Azure Cloud Shell')) 'Azure profile deactivated'
$p = Start-Process -FilePath "$dest\wt-rs-setup.exe" -ArgumentList '--quiet --uninstall' -PassThru -WindowStyle Hidden -Wait
for ($i=0; $i -lt 30 -and (Test-Path $key); $i++) { Start-Sleep -Milliseconds 300 }
Assert-Setup (!(Test-Path $key) -and !(Test-Path $resume) -and !(Test-Path $menu) -and !(Test-Path "$dest\wt-rs-setup.exe") -and !(Test-Path "$dest\wt.exe")) 'Uninstall via registered setup'
Assert-Setup (((Get-Content $unknown) -eq 'untouched') -and ((Get-Content $sentinel) -eq 'preserve')) 'User files and settings retained'
Remove-Item -LiteralPath $sentinel,$unknown,$source
if (!(Get-ChildItem -LiteralPath $dest -Force)) { Remove-Item -LiteralPath $dest }
