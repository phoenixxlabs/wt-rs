# Using wt-rs

## Manual updates

Open the arrow beside **+** and choose **Check for updates**, or find that
command in **Ctrl+Shift+P**. Only this action starts the check. If a newer
stable release is available, choose whether to open the installer download
in your browser. Finish your sessions and close wt-rs before running Setup.
Portable users can get the matching ZIPs from GitHub Releases.

## Tabs and panes

| Action | Default shortcut |
| --- | --- |
| New tab or window | Ctrl+Shift+T or Ctrl+Shift+N |
| Next or previous tab | Ctrl+Tab or Ctrl+Shift+Tab |
| Split automatically | Alt+Shift+D |
| Zoom or restore the focused pane | Ctrl+Shift+Z |
| Close the focused pane | Ctrl+Shift+W |
| Copy or paste | Ctrl+Shift+C or Ctrl+Shift+V |
| Find, next match, previous match | Ctrl+Shift+F, F3, Shift+F3 |
| Toggle broadcast input | Ctrl+Alt+B |
| Toggle full screen | F11 |

Broadcast sends input to multiple panes. Check the destinations before typing.
A new launch can forward its arguments to an existing wt-rs process. Close all
windows normally before changing process-wide environment options.

## Settings and recovery

Open Settings with Ctrl+Shift+Comma. Choose **Open JSON file** to edit
`%APPDATA%\wt-rs\settings.json`. Comments and trailing commas are accepted.
The following example assumes cmd-rs is installed under Local AppData or on PATH.

```json
{
  "defaultProfile": "cmd-rs",
  "colorScheme": "Tokyo Night",
  "font": { "face": "Cascadia Mono", "size": 12 },
  "historySize": 20000,
  "restoreLayout": true
}
```

With layout restoration enabled, closing the last window records profiles,
directories, tab names and colours, split proportions and focus in `session.json`.
Save your work first. Running commands, shell variables and scrollback end
with the shell. A settings read error uses defaults for that run. Back up the
file before repairing its encoding or syntax.

## Import Windows Terminal settings

Run from the extracted folder. The first command previews the import and the
second merges it. Add `--from "C:\path\settings.json"` to specify a source.
PowerShell waits for the GUI executable when its output is piped.

```powershell
.\wt.exe --migrate-wt | Out-Host
.\wt.exe --migrate-wt --apply | Out-Host
```

Review imported command lines and bindings before launching profiles. See
`migration-report.txt` in the settings directory. To undo the settings merge,
close wt-rs and copy the reported `settings.before-migration*.json` backup
over `settings.json`. Copied images are separate files.

### Azure Cloud Shell

The importer saves Windows Terminal Azure profiles and their appearance.
Install [wt-azure.exe](AZURE.md) beside wt.exe to activate them. Sign in with
Azure CLI separately. Migration never contacts Azure or copies a sign-in.

## Remove the portable build

If you selected wt-rs as your default terminal, restore the previous choice
before removing the application folder. Close all windows normally and keep
the AppData directory if you want your settings and layout for later.
