param([string]$Executable)
$ErrorActionPreference = 'Stop'
if (!$Executable) {
    $meta = cargo metadata --locked --no-deps --format-version 1 --manifest-path "$PSScriptRoot/../Cargo.toml" | ConvertFrom-Json
    $Executable = Join-Path $meta.target_directory 'release/wt.exe'
}
$log = [IO.Path]::GetTempFileName()
try {
    $process = Start-Process -FilePath $Executable -ArgumentList '--memtest' -WindowStyle Hidden -RedirectStandardOutput $log -Wait -PassThru
    Get-Content $log
    if ($process.ExitCode) { throw "Memory test exited with $($process.ExitCode)" }
} finally { Remove-Item -LiteralPath $log }
