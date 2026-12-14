<p align="center">
  <a href="https://phoenixxlabs.com"><img src="docs/images/phoenixxlabs.png" width="76" height="76" alt="PhoenixxLabs"></a>
</p>

<h1 align="center">wt-rs</h1>

<p align="center">A native Windows terminal with tabs and split panes, written in Rust.</p>

<p align="center">
  <a href="#get-started">Get started</a> ·
  <a href="#licensing">Licensing</a> ·
  <a href="docs/GUIDE.md">User guide</a> ·
  <a href="CHANGELOG.md">What’s new</a>
</p>

Run PowerShell, Command Prompt,
[cmd-rs](https://github.com/phoenixxlabs/cmd-rs), Git Bash and WSL side by side.
Drag a tab into a new window, split it into panes or zoom in on one command.
DirectWrite draws the text. The terminal also displays Sixel and Kitty graphics.

<p align="center">
  <a href="docs/images/split-panes.png"><img src="docs/images/split-panes.png" width="960" alt="PowerShell listing a project beside cmd-rs inspecting its build log, with three named tabs open"></a>
</p>

[User guide](docs/GUIDE.md) | [Source map](docs/ARCHITECTURE.md) | [Release guide](docs/RELEASE.md) | [Changes](CHANGELOG.md)

## Licensing

**Free for personal and other non-commercial use. Paid work requires a commercial licence.**

| How you use it | What you need |
| --- | --- |
| Personal scripts, study or a hobby project | Free under [PolyForm Noncommercial 1.0.0](LICENSE) |
| Use by a school, charity or another [qualifying organisation](COMMERCIAL-LICENSE.md#free-use) | Free under the same licence |
| Paid work, including freelance work on your own computer | [Commercial licence](https://phoenixxlabs.com/pricing) |
| A computer owned, leased or managed by a for-profit business | Commercial licence, even for occasional use |
| Evaluating it for your organisation | Up to **3 devices for 30 days** without buying a licence |
| Bundling it commercially with a product, image or service | [Separate written agreement](COMMERCIAL-LICENSE.md#redistribution) |

One licence covers wt-rs, cmd-rs and notepad-rs. Device licences are a one-off purchase. Site licences renew yearly.

[Compare prices](https://phoenixxlabs.com/pricing) · [Licensing guide](COMMERCIAL-LICENSE.md) · [Commercial terms](https://phoenixxlabs.com/terms)

## Get started

Find the Windows x64 installer and portable archives on the
[GitHub Releases page](https://github.com/phoenixxlabs/wt-rs/releases).

Run `wt-rs-setup.exe` to install for your Windows account in
`%LOCALAPPDATA%\Programs\wt-rs`. Launch **wt-rs** from Start. The desktop
shortcut and Azure Cloud Shell helper are optional. Setup leaves your default
terminal unchanged. Close active sessions before upgrading. To remove wt-rs,
use **Settings > Apps > Installed apps**. Your settings stay in place.

For portable use, extract the terminal ZIP into its own folder. In PowerShell,
use an explicit path because Windows Terminal uses the same executable name.

```powershell
.\wt.exe -p "Command Prompt" -d "$HOME"
.\wt.exe --cols 120 --rows 32 -- powershell.exe -NoLogo
```

Press **Ctrl+Shift+P** for the command palette or **Ctrl+Shift+,** for settings.
Use **Alt+Shift+D** to split the current tab. With automatic recovery and
`restoreLayout` enabled (the defaults), closing the window ends its shells
without prompting. A normal launch reopens the last layout with fresh shells.

Choose **Layout** to move the tabs to the top, left, right or bottom of the window.

<p align="center">
  <a href="docs/images/tab-layout.png"><img src="docs/images/tab-layout.png" width="960" alt="The Layout menu showing four tab positions and the Always show tabs switch"></a>
</p>

## Resume a window

Open the arrow beside **+** and choose **Recently Closed** to restore a tab,
split pane or window. Choose **Remove an entry** to permanently delete a
saved layout from that history. Use **Saved sessions** for named workspaces. Start **Resume wt-rs** or run `wt.exe --restore` for the last
closed window. See [session recovery](docs/GUIDE.md#session-recovery) for
storage, limits and privacy settings.

## Check for updates

Choose **Check for updates** from the new-tab menu or search for it with
**Ctrl+Shift+P**. There are no automatic update checks. You decide whether
to install a verified update across your running windows. See the
[guide](docs/GUIDE.md) for session continuity and portable downloads.

## Azure Cloud Shell

[Install the optional wt-azure helper](docs/AZURE.md) for a Cloud Shell pane
using your Azure CLI account. Setup adds the `azure` and `azure-rs.exe` commands.
The profile installs Microsoft Azure CLI on first use if missing. Windows Terminal imports retain the profile
even if you add the helper later. The base ZIP contains only the local terminal.

## Build from source

Use stable Rust for x64 MSVC, Visual Studio C++ Build Tools and a Windows SDK.

```powershell
.\scripts\build-release.ps1
.\target\release\wt.exe
```

The binary uses the in-process console server by default. Set
`$env:WT_RS_NATIVE_CONSOLE = '0'` before starting a new process to try the
Windows pseudoconsole. See [Contributing](CONTRIBUTING.md) for tests and benchmarks.

Third-party dependencies retain their own [licences and notices](docs/dependency-notices.txt).
