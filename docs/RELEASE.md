# Windows x64 release

Run the checks in [Contributing](../CONTRIBUTING.md) from a clean checkout.
The build needs the x64 MSVC toolchain and Windows SDK. A local vendor folder
is optional. Check that rc.exe embeds the generated icon.

## Package

```powershell
cargo fetch --locked
.\scripts\update-notices.ps1 -Check
.\scripts\package-release.ps1
Get-FileHash .\dist\*.zip,.\dist\*.exe -Algorithm SHA256
```

For a tagged release, pass the matching workspace version with the `-Tag` option. After dependency changes,
review each new licence and regenerate notices by dropping `-Check`. The
script creates separate terminal and Azure add-on ZIPs. The former must
exclude wt-azure.exe and the latter must exclude wt.exe. Setup bundles both components
and uses Windows .NET Framework WPF and its C# compiler for the installer UI.
The terminal and Azure helper are Rust executables. Check the branding with
`./dist/wt-rs-setup.exe --preview setup.png` in a clean account. The image
includes the account path. Test install, update and removal in Windows Sandbox.
Sign the executable before publishing a signed release and regenerate its
checksum after signing. Compare all three hashes with `dist\SHA256SUMS`. Extract into a
new folder and run the commands below from there.

```powershell
.\wt.exe --selftest scene.png | Out-Host
$env:WT_SELFTEST_SCHEME = 'GitHub Light'
.\wt.exe --selftest light.png | Out-Host
.\wt.exe --memtest | Out-Host
```

Use a disposable Windows account for UI checks. Captures may contain local
paths. Inspect glyphs, selection, title bar, focus, settings and split borders.
Run `--selftest-window` in an interactive desktop for drag, detach and window
handoff. Check normal exit and reopening after saving a split layout. Confirm
the app remains usable with Windows ConPTY. Exercise default-terminal changes
and restoration separately in a disposable VM.

Record private bytes, working set, Windows build, backend and tab count.
The memory test uses a hidden 120 by 30 window and excludes child processes.
Frame rendering and large scrollback workloads need separate measurements.

## Draft

Use a GitHub noreply address and review the staged paths before committing.
Run `python scripts/check-privacy.py --history` before tagging. The tag workflow
calls CI and collects Setup, both archives, SHA256SUMS and the two licence files
for a GitHub draft release. Check the tag, contents, checksums, compatibility test
coverage and changelog before publishing. Keep the previous archive for
rollback. Close windows normally and back up AppData before switching builds.

## Manual update feed

Publish a reviewed stable release as latest with a three-part version tag.
The public mirror polls GitHub Releases and checks the published package
digests before advancing `https://cdn.phoenixxlabs.com/wt-rs/latest.json`.
Keep server credentials and CDN upload steps out of this repository.
Verify the versioned downloads and manifest against GitHub. Never overwrite
a published version. Check that the preceding build offers the newer one
and the new build reports itself current.
