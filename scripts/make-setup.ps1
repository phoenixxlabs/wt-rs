# Package the per-user installer with the Windows .NET Framework compiler.
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Stage,[Parameter(Mandatory)][string]$Addon,
      [Parameter(Mandatory)][string]$Version,[Parameter(Mandatory)][string]$Output)
$ErrorActionPreference = 'Stop'
$net = Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319'
$src = Join-Path (Split-Path $PSScriptRoot) 'installer'
# Cargo places build outputs under either wt-<hash>/out or wt/<hash>/out.
$build = Join-Path (Split-Path $Stage) 'release\build'
$icon = Get-ChildItem -LiteralPath $build -Filter wt.ico -File -Recurse |
    Where-Object { $_.FullName -match '\\build\\wt(?:-|\\)[0-9a-f]+\\out\\wt\.ico$' } |
    Sort-Object LastWriteTimeUtc -Descending | Select-Object -First 1
if (!$icon) { throw 'Missing the terminal icon. Install the Windows SDK and rebuild wt.' }
$versionSource = Join-Path (Split-Path $Stage) 'SetupVersion.cs'
"[assembly: System.Reflection.AssemblyVersion(""$($Version.Split('-')[0]).0"")]" | Set-Content $versionSource -Encoding ascii
$opts = @('/nologo','/target:winexe','/platform:x64','/optimize+','/utf8output',
    "/out:$Output","/win32icon:$($icon.FullName)","/resource:$($icon.FullName),wt.ico",
    "/resource:$src\Setup.xaml,Setup.xaml","/resource:$Addon\wt-azure.exe,wt-azure.exe",
    "/win32manifest:$PSScriptRoot\..\crates\wt\wt.manifest",'/r:System.Xaml.dll','/r:Microsoft.CSharp.dll')
foreach ($lib in 'WindowsBase','PresentationCore','PresentationFramework') {
    $opts += "/r:$net\WPF\$lib.dll"
}
foreach ($file in Get-ChildItem -LiteralPath $Stage -File -Recurse) {
    $opts += "/resource:$($file.FullName),$($file.Name)"
}
& "$net\csc.exe" @opts "$src\Setup.cs" "$src\Install.cs" $versionSource
if ($LASTEXITCODE) { throw 'Installer build failed.' }
