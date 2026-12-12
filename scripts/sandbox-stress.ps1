# Run inside Windows Sandbox. Supply the old and new release stress examples in C:\WtStressBin.
$ErrorActionPreference = 'Stop'
$env:WT_RS_NO_TRIM = '1'
$results = 'C:\WtStressResult'
$root = Join-Path $env:TEMP ("wt-stress-" + [guid]::NewGuid())
New-Item -ItemType Directory $root | Out-Null
$env:APPDATA = $root
Get-CimInstance Win32_OperatingSystem | Select-Object Caption,Version,BuildNumber | Out-File "$results\os.txt"
foreach ($build in 'before','after') {
    $exe = Join-Path $root "$build.exe"
    Copy-Item "C:\WtStressBin\$build.exe" $exe
    $lines = foreach ($case in 'short','plain','colour','unicode','wrap','continuous','multi','idle','sparse','images','glyphs','repeat','logs','dense','rainbow','links','fleet') {
        $info = [Diagnostics.ProcessStartInfo]::new($exe,$case)
        $info.RedirectStandardOutput = $true
        $info.UseShellExecute = $false
        $info.CreateNoWindow = $true
        $child = [Diagnostics.Process]::Start($info)
        while ($null -ne ($line = $child.StandardOutput.ReadLine())) {
            $child.Refresh()
            $private = [math]::Round($child.PrivateMemorySize64 / 1MB,2)
            $peak = [math]::Round($child.PeakPagedMemorySize64 / 1MB,2)
            "$case $line private=$private peakCommit=$peak"
        }
        $child.WaitForExit()
        if ($child.ExitCode) { throw "$build $case failed ($($child.ExitCode))" }
        $child.Dispose()
    }
    $lines | Set-Content "$results\$build.log" -Encoding ascii
}
