# Using wt-rs

## Manual updates

Open the arrow beside **+** and choose **Check for updates**, or find that
command in **Ctrl+Shift+P**. Only this action starts the check. If a newer
stable release is available, confirm to update the installed copy. wt-rs
checks the installer size and SHA-256 digest and keeps your Azure and
desktop shortcut choices. Portable copies offer a browser download.

Compatible windows switch to the new interface after Setup finishes.
Finish any open settings edit or dialog to let the switch proceed. The
previous process hosts existing shells until those panes close. Leave it
running. Windows from 0.1.0 keep working and pick up the update next launch.

### Retire replaced sessions

For a normal live update, leave all shells and hosts running. If you manually
reopened sessions elsewhere, verify the replacements first. In the old window,
Ctrl-click the replaced tabs, right-click one and choose **Close selected tabs**.
Confirm the selection. This ends the selected processes, including split panes.
With recovery enabled, wt-rs saves the surviving layout first. If every tab is
moving, close the old window normally. Avoid ending individual processes in
Task Manager or PowerShell, which can leave exit messages in the old window.

If a shell exits unexpectedly, its transcript stays available under the default
close setting. Press Enter to start the current profile again or Escape to
dismiss the pane. Restarting starts a fresh shell and cannot resume a running job.

### Return to running sessions

To keep exact state across all programs, right-click empty space on the tab
bar or open **Saved sessions**, choose **Keep sessions running in tray** and
confirm. This leaves jobs and network connections running. Open wt-rs again
without arguments or click its tray icon to return to the same processes,
scrollback and unsent input. A reboot, sign-out or full exit ends this state.

Closing the window still exits. Restoring a layout after exit opens fresh
shells. wt-rs asks before launching saved SSH or custom command profiles.
Declining opens a local Command Prompt. Commands typed into a shell are never
replayed, including SSH commands. Shell startup scripts remain under the
shell's control.

### Claude Code conversations

On Windows, wt-rs checks Claude Code's interactive session records when
saving a layout. A pane with one matching conversation stores its ID and
local project directory in the encrypted layout. **Saved sessions** marks
these entries **with Claude**. Restore uses the installed Claude CLI with
the exact ID and skips conversations already running. No prompt, permission
flags or shell command line is saved. A missing CLI or project falls back to
the profile. Keep the original Claude transcript on this account.

Older saves without a conversation ID open fresh shells. To restore into a
single running window from the command line, use `wt.exe --restore-here name`.

## Shell profiles

Right-click empty space on the tab bar and hover over **New tab with profile**.
Click a shell in the submenu to open it in a new tab. Scroll the list for more
profiles, or use the arrow keys and Enter.

You can also open the arrow beside **+** and select a shell. If the window is short,
type part of the profile name in the search box and press Enter.
A profile with a starting directory opens there, including the Linux home
directory for detected WSL distributions.

wt-rs detects shells at startup. Opening the menu after 30 seconds triggers
another local scan in the background. **Detect installed shells** starts
one immediately. Reopen the menu to see new entries. Existing profile names,
customisations and hidden profiles are preserved.

Detection includes Git for Windows, registered WSL distributions, PowerShell,
cmd-rs, Nushell, Elvish, Xonsh, PowerShell Preview and standard MSYS2 and
Cygwin installations. A new PATH entry may require a new terminal process.
Use Settings to add a custom command line for other shells.

## Tabs and panes

Click **Layout** beside the minimise button or press **Ctrl+Shift+L**.
Choose a window diagram to move the tabs. You can also use the arrow keys
and Enter, or Esc to cancel. The button stays put even when the tab bar
is hidden. Use **Always show tabs** to keep the bar visible for one tab.
The same picker opens from a tab's right-click menu and from
**Settings > Appearance > Tab position**. The default is
**top**. Choose **left** or **right** for a vertical list with horizontal
labels, or **bottom** for a lower strip. The JSON key is `tabPosition`.
Hover over a tab to read its full title. Scroll the wheel over the strip
to switch tabs. Right-click empty space on the tab bar to open a new tab
or window, choose a profile, manage groups, move the bar, open saved sessions
or change settings. Left-drag the same space to move the window.

Drag the divider between a left or right sidebar and the terminal to change
the width. Release to save it for both sides, press **Esc** to cancel, or
double-click the divider to restore 212 logical pixels. You can also adjust
**Settings > Appearance > Sidebar width** (JSON key `sidebarWidth`).
On smaller windows the sidebar shrinks to leave room for the terminal.
Enlarging the window restores your preferred width.

### Select and copy text

Drag across text to select it. With **Copy on select** enabled, release the
button to copy. Otherwise use Ctrl+C or right-click the selection. A click
without a drag still activates interactive controls. For applications that
track mouse movement or dragging themselves, hold Shift while selecting.

Right-click to paste clipboard text. After a successful automatic copy,
the first right-click pastes even while the selection is highlighted.
If automatic copying is off or failed, right-click copies and clears the
selection first. Middle-click pastes even with a selection. In applications
that capture dragging or mouse motion, hold Shift while clicking to use these clipboard shortcuts. Ctrl+V and
Ctrl+Shift+V also paste. The same multiline warning applies to all methods.

### Scroll inside a terminal

Over terminal text, the wheel scrolls local history or sends wheel events to
an application that handles the mouse. Hold Shift to bypass mouse reporting.
Full-screen applications on the alternate screen have no local scrollback.
If they disable wheel-to-arrow translation without requesting mouse tracking,
wt-rs forwards clicks and releases, plus three wheel steps per notch at
default sensitivity. Hold Shift to select text locally. Applications that
request mouse tracking continue to receive one step per notch by default.

### Organise session groups

Start on one terminal tab. **Ctrl-click** other tabs to add them to the
selection, or Ctrl-click a selected tab to deselect it. The highlighted tabs
can be anywhere in this window. Drag any selected tab to move them together.
If the target group is out of view, keep dragging and scroll the wheel over
the sidebar to bring it into view without switching shells.

- Drop on **New group** or the centre of an ungrouped tab to create a group.
  Dropping on a tab includes that terminal in the new group.
- Drop on a group header or the centre of a grouped tab to join its group.
- Drop on **Remove from group** to keep the sessions open as individual
  tabs. A group disappears when its last member leaves or closes.
- Drop at the insertion line near a tab edge to reorder tabs without changing
  membership. **Shift-drag** a member to move its whole group together.

Press **Esc** during a drag to cancel it, or while idle to clear the selection.
The **Groups** menu also works with a selection. For a precise position,
right-click a tab and choose **Move tab** or **Move group**, then select a
destination by name or choose **At the end**.

Select **Groups** beside **Layout** and choose **New Group**. Groups are
named **New Group**, **New Group 2** and so on. Each group has a single header
above its terminals. Sidebars indent the terminals under that header.
Click a header to hide or show its terminals. The active shell keeps running.
Drag the header to move the whole group. Double-click the header or the
group name in the directory to rename it in place. Type a name and press Enter to
save or Escape to cancel. Right-click the name for group actions.
Open **Groups** again and choose
**Add open tabs** to add more terminals. Select **Done** or press Escape
when finished. Moving a tab from another group keeps its shell running.
Type a group or tab name to filter the list. Select a tab to switch to it.
Use the arrow keys to move between rows and Enter to choose one.
Use the same menu to open a new tab in the group, rename it, remove one tab
or ungroup all members. Right-click a tab to manage it directly.
To move a live terminal between windows, drag a single tab out of its bar,
then release it at the insertion line on the other window's tab bar or sidebar.
Keep **Drag a tab out into a window** enabled. Dropping outside a tab bar leaves a separate
window. Split panes, scrollback and running commands travel together.
The source waits for the destination to select the incoming tab before it
releases the original. If the transfer fails, the original session stays open.
Independent windows must use the same wt-rs executable, version, Windows
sign-in and elevation. The source process can stay in the background until
the transferred shells close.

Groups belong to a window. Group names and tab names follow detached tabs
and are saved with **Restore layout**.

Double-click a terminal title to rename it in place. Press Enter to save or
Escape to cancel. Clear the name to restore automatic titles.
Choose **Rename tab** to pin a custom name even when the shell changes its
title. **Reset tab name** returns to the profile title. Leave **Tab title**
blank in the profile to use the title from the shell.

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
Windows file notifications reload external edits, including atomic replacements.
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

### Session recovery

Open **Recently Closed** from the arrow beside **+**, the tab bar context
menu or **Ctrl+Shift+P**. Selecting an entry restores its layout in the
current window. Closing a split by itself saves it as a single tab. Tabs
closed together are one entry. Individual tabs are never used for automatic
startup. Turn off automatic recovery to stop recording new entries.

To permanently remove one local entry, choose **Remove an entry**, select
it and confirm. This deletes that encrypted layout, including its place
in the window relaunch queue. It does not delete separate named saves,
application transcripts or files in the project.

Closing a pane ends its attached SSH client. History contains no live
connection, terminal input or SSH credentials. An SSH profile requires new
consent when restored. An SSH command typed at a shell is not replayed.
Keeping a window running in the tray is different from closing it and
leaves connections active.

Use **Saved sessions** in the arrow menu beside **+**, or search for **Sessions**
in **Ctrl+Shift+P**. Choose **Save current session** and enter a name such as
`PhoenixxLabs`. Select that name later to append its tabs to your window.
**Undo last restore** asks before closing the restored tabs, including new
work in them. Search by name, age or tab count. To remove a save, choose
**Delete a session**, select the entry and confirm.

| Launch | Result |
| --- | --- |
| **Resume wt-rs** in Start or `wt.exe --restore` | Reopen the most recent usable closed window. |
| `wt.exe --restore PhoenixxLabs` | Open a named save in a new window. |
| `wt.exe --list-sessions \| Out-String` in PowerShell | List names, closed-window IDs and ages. |
| `wt.exe --restore auto-0123456789abcdef` | Open a specific closed window by ID. |

Automatic recovery is enabled by default. A changed window is checkpointed
after changes settle and again on close. Active windows are excluded from
the list. After a crash the last completed checkpoint becomes available.
Cleanup retains up to 12 closed windows and 12 tab or pane entries separately. Named saves remain until deleted. Names
use 1 to 32 ASCII letters, digits, hyphens or underscores, ignore case and
cannot start with `auto-`. Existing saves are never overwritten.

**Restore tabs on launch** and **Automatic session recovery** are on by
default. With both enabled, X, Alt+F4 and Quit save the layout and end the
shells without a confirmation. If the save fails you can cancel and retry.
A normal start opens fresh shells with the saved profiles,
local folders, titles, groups, colours, split layout and focus. Running jobs,
scrollback and unsaved input end with the old shells. An explicit command,
profile or starting directory takes priority over automatic restore.
If another window is still open, launching wt-rs again reopens the most
recent window closed in that process, once per closure. **New window**
always starts fresh.

Disable **Restore tabs on launch** to start fresh and keep the multiple-pane
close warning when confirmation is enabled. A legacy `session.json` can
still be read if no closed window is available. New recovery files use
Windows user protection (DPAPI) under `%LOCALAPPDATA%\wt-rs\recovery`.
Names and timestamps remain visible. Keep secrets out of save names.
Turn off **Automatic session recovery** in Startup, use the per-window
option in **Saved sessions**, or set `WTRS_RECOVERY=0` before launch to prevent
automatic checkpoints. Named saves and shell history are separate.

Recovery opens profiles with their normal startup commands and restores
tab groups, custom names, colours, pane splits, proportions and focus.
It uses the last local folder reported by the shell (OSC 7 or OSC 9;9)
or the launch folder when no report was received. Missing folders fall
back to the profile. Recovery never replays a saved command or restores
running processes, scrollback, environment variables or unsent input.
For cmd-rs history suggestions and directory stacks, use its own
`session restore` inside that shell.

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
