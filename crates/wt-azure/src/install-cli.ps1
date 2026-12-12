# Embedded in wt-azure.exe. Run only for a missing CLI on profile launch or --install-cli.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$version = '2.94.1'
$hash = '105BAEC398C3D4026AEFCA78642D9023D2CD9973C1735986F729131742BDDF62'
$parent = Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'Programs'
$root = Join-Path $parent ('AzureCLI-' + $version)
$bin = Join-Path $root 'bin'
$stage = Join-Path $parent ('azure-cli-' + [guid]::NewGuid().ToString('N'))
if (!(Test-Path -LiteralPath (Join-Path $bin 'az.cmd') -PathType Leaf)) {
    if (Test-Path -LiteralPath $root) { throw 'Azure CLI destination already exists. Check the installation folder.' }
    Write-Host ('Installing Microsoft Azure CLI ' + $version + ' for your Windows account (89 MiB download)...')
    New-Item -ItemType Directory -Path $stage -Force | Out-Null
    try {
        $zip = Join-Path $stage 'cli.zip'
        $files = Join-Path $stage 'files'
        $url = 'https://azcliprod.blob.core.windows.net/zip/azure-cli-' + $version + '-x64.zip'
        Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $zip
        if ((Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash -ne $hash) { throw 'Azure CLI download checksum mismatch.' }
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        [IO.Compression.ZipFile]::ExtractToDirectory($zip,$files)
        if (!(Test-Path -LiteralPath (Join-Path $files 'bin\az.cmd') -PathType Leaf)) { throw 'Missing Azure CLI launcher.' }
        [IO.Directory]::Move($files,$root)
    } finally {
        if ([IO.Path]::GetDirectoryName($stage) -eq $parent -and [IO.Path]::GetFileName($stage) -match '^azure-cli-[0-9a-f]{32}$') {
            Remove-Item -LiteralPath $stage -Recurse -Force
        }
    }
}
$key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment')
try {
    $raw = $key.GetValue('Path','',[Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
    if ([Environment]::ExpandEnvironmentVariables($raw).Split(';') -notcontains $bin) {
        $kind = if ($key.GetValueNames() -contains 'Path') { $key.GetValueKind('Path') } else { [Microsoft.Win32.RegistryValueKind]::ExpandString }
        if ($raw -and !$raw.EndsWith(';')) { $raw += ';' }
        $key.SetValue('Path', $raw + $bin, $kind)
    }
} finally { $key.Dispose() }
Write-Host 'Azure CLI is ready. New shells can run az.'
