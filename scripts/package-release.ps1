[CmdletBinding()]
param([string]$Tag)
$ErrorActionPreference = 'Stop'
Push-Location (Split-Path $PSScriptRoot)
try {
    $meta = cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json
    if ($LASTEXITCODE) { throw 'Cannot read Cargo metadata.' }
    foreach ($package in $meta.packages) {
        if ($package.license -cne 'PolyForm-Noncommercial-1.0.0') {
            throw "Review first-party licensing for $($package.name)."
        }
    }
    $version = ($meta.packages | Where-Object name -eq wt).version
    if (!$version -or ($Tag -and $Tag -cne "v$version")) { throw "Expected tag v$version." }
    if (!(rustc -vV | Select-String '^host: x86_64-pc-windows-msvc$') -or $env:CARGO_BUILD_TARGET) {
        throw 'Use native x64 MSVC Rust with CARGO_BUILD_TARGET unset.'
    }
    & "$PSScriptRoot/build-release.ps1"
    & "$PSScriptRoot/update-notices.ps1" -Check
    $dist = New-Item -ItemType Directory -Force dist
    $stage = New-Item -ItemType Directory (Join-Path $meta.target_directory ([guid]::NewGuid().ToString()))
    Copy-Item (Join-Path $meta.target_directory 'release/wt.exe') $stage.FullName
    Copy-Item README.md,LICENSE,COMMERCIAL-LICENSE.md,CHANGELOG.md,SECURITY.md,CONTRIBUTING.md $stage.FullName
    $docs = New-Item -ItemType Directory (Join-Path $stage.FullName 'docs')
    Copy-Item docs/images -Destination $docs.FullName -Recurse
    Copy-Item docs/MEMORY.md $docs.FullName
    Copy-Item docs/GUIDE.md,docs/AZURE.md,docs/ARCHITECTURE.md,docs/RELEASE.md,docs/dependency-notices.txt $docs.FullName
    $addon = New-Item -ItemType Directory (Join-Path $meta.target_directory ([guid]::NewGuid().ToString()))
    Copy-Item (Join-Path $meta.target_directory 'release/wt-azure.exe') $addon.FullName
    Copy-Item LICENSE,COMMERCIAL-LICENSE.md,CONTRIBUTING.md $addon.FullName
    $guide = New-Item -ItemType Directory (Join-Path $addon.FullName 'docs')
    Copy-Item docs/AZURE.md,docs/dependency-notices.txt $guide.FullName
    $packages = [ordered]@{ 'wt-rs' = $stage; 'wt-azure' = $addon }
    $hashes = foreach ($item in $packages.GetEnumerator()) {
        $name = "$($item.Key)-$version-windows-x64.zip"
        $zip = Join-Path $dist.FullName $name
        Compress-Archive -Path "$($item.Value.FullName)/*" -DestinationPath $zip -Force
        $hash = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLowerInvariant()
        "$hash  $name"
    }
    $setup = Join-Path $dist.FullName 'wt-rs-setup.exe'
    & "$PSScriptRoot/make-setup.ps1" -Stage $stage.FullName -Addon $addon.FullName -Version $version -Output $setup
    $hashes += (Get-FileHash $setup -Algorithm SHA256).Hash.ToLowerInvariant() + '  wt-rs-setup.exe'
    [IO.File]::WriteAllText((Join-Path $dist.FullName 'SHA256SUMS'), ($hashes -join "`n") + "`n", [Text.Encoding]::ASCII)
    python "$PSScriptRoot/check-privacy.py" --packages
    if ($LASTEXITCODE) { throw 'Release privacy check failed.' }
    Write-Output $hashes
} finally { Pop-Location }
