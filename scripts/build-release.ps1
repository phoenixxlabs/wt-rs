[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'
Push-Location (Split-Path $PSScriptRoot)
$old = $env:CARGO_ENCODED_RUSTFLAGS
try {
    $flags = @('-C','target-feature=+crt-static')
    foreach ($root in @($env:USERPROFILE,$env:CARGO_HOME,$env:RUSTUP_HOME,$env:TEMP,$env:CARGO_TARGET_DIR)) {
        if ($root) {
            $path = [IO.Path]::GetFullPath($ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($root))
            $flags += "--remap-path-prefix=$path=/build"
        }
    }
    $flags += "--remap-path-prefix=$PWD=/wt-rs"
    $env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]31
    cargo build --locked --release -p wt -p wt-azure
    if ($LASTEXITCODE) { throw 'Release build failed.' }
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $old
    Pop-Location
}
