# Azure Cloud Shell for wt-rs

This optional x64 helper opens a remote shell inside a terminal pane using
the active Microsoft Azure CLI account and tenant. Local files and working
directories stay on your PC. This preview targets Azure public cloud.

## Install

Select **Azure Cloud Shell** in wt-rs Setup. Start the installed **wt-rs**
from Start. Pick **Azure Cloud Shell** from the new-tab menu or run
`azure`, `azure-rs.exe` or `wt-azure` in a new shell. The profile appears
automatically beside your existing profiles. Use `.\wt.exe --list-profiles
| Out-Host` in the installation folder to inspect the active list.

First launch reuses Microsoft Azure CLI if present. Otherwise the connector
downloads Microsoft's x64 ZIP (about 89 MiB), verifies its SHA-256, and
installs it in `%LOCALAPPDATA%\Programs\AzureCLI-2.94.1` for your account.
It adds the CLI bin directory to your user PATH. Use `azure --install-cli`
to do just this step. Follow Microsoft's sign-in prompt and select your
subscription. If required, finish first-use setup at
[Azure Cloud Shell](https://shell.azure.com). Review subscription and
storage choices there. Type `exit` to leave your remote session.

Portable users can copy **wt-azure.exe** from the matching add-on ZIP next
to **wt.exe**. The same profile appears after restarting. Run
`.\wt-azure.exe` directly for portable use. Setup alone adds the aliases.

## Import from Windows Terminal

Preview with `.\wt.exe --migrate-wt | Out-Host` in PowerShell.
Add `--apply` before the pipe to save the settings and keep a backup.
The imported command `wt-azure.exe` resolves beside wt.exe. The profile
stays inactive while the helper is missing. Hidden profiles remain hidden.
Windows Terminal sign-in data is never imported.

## Troubleshooting

- Run `.\wt-azure.exe --check` to locate Azure CLI without signing in or
  opening a network connection. Restart the terminal after changing PATH.
- Run `.\wt-azure.exe --shell bash` or `.\wt-azure.exe --shell pwsh` in
  a local pane to override your preferred shell for one session.
- Use `az login --tenant TENANT_ID` locally to change tenants. Reopen the
  profile if the session expires or disconnects.
- WinHTTP connects via HTTPS and secure WebSockets. The helper keeps the
  access token in memory and leaves sign-in storage to Azure CLI. Avoid
  sharing terminal captures containing private account details.
- This preview follows the [Windows Terminal connector](https://github.com/microsoft/terminal/blob/main/src/cascadia/TerminalConnection/AzureConnection.cpp).
  It depends on preview service endpoints. Sovereign clouds and automatic
  reconnection are outside this version.
- To remove the connector, close wt-rs and deselect Azure in Setup. For
  portable installs remove wt-azure.exe. Imported settings and the shared
  Microsoft CLI stay in place. See [Microsoft's Windows CLI instructions](https://learn.microsoft.com/cli/azure/install-azure-cli-windows)
  for ZIP updates and removal.

## Development

Build with `cargo build --locked --release -p wt -p wt-azure`.
Run `cargo test --locked --release -p wt-config -p wt-azure` offline after
fetching dependencies. Before distributing, check real Bash and PowerShell
sessions, Unicode input, Ctrl+C, resizing, exit and recovery after a disconnect
in a test subscription.
