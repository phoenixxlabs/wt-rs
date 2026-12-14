# Changelog

## 0.1.33

- Restore closed windows, tabs and split panes from Recently Closed, or
  permanently remove individual entries. Named saves remain separate.
- Closing a pane disconnects its attached SSH client. Restoring a shell
  does not replay SSH commands typed at its prompt.
- Keep a window and its running sessions in the tray with explicit consent.
  Ask before restoring SSH and custom command profiles.
- Apply the final terminal size after dragging. Keep scrolled conversations
  anchored during reflow and preserve cursor position after wide characters.
- Resume identified Windows Claude Code conversations from encrypted
  sessions, including individual split panes, and skip running copies.
- Close selected tabs together and checkpoint remaining sessions before
  retiring their shells. Reject stale confirmations after pane changes.
- Handle shell exits during live handoff once. Keep failed shell output
  available for copying and let Enter restart the current profile.
- Save the layout and exit without prompting when automatic recovery and
  restore on launch are enabled. Both default to on. Reopen fresh shells
  with the saved tabs, splits and collapsed groups on the next launch.
- Restore a closed window on an ordinary relaunch even when another wt-rs
  window is still open.
- Reuse compatible shell hosts across live updates, stream terminal snapshots
  and share identical scrollback data again after moving tabs.

## 0.1.25

- Move tabs to any window edge with **Layout** or Ctrl+Shift+L, resize the
  sidebar and hover over a tab to read its full title.
- Select multiple tabs, organise them in collapsible groups and rename tabs
  and groups in place. Custom names take priority over application titles.
- Drag a running terminal and its split panes between compatible windows.
- Discover installed shells and open them from the profile submenu.
- Resume closed windows, recover interrupted layouts and manage protected
  named sessions.
- Keep running shells connected while updating compatible installed windows.
  Verify the installer size and SHA-256 digest before launching Setup.
- Improve wheel scrolling, mouse reporting, selection and paste in interactive
  applications. Right-click pastes after a successful automatic copy.
- Batch output notifications, skip redundant redraws and reuse tab text
  layouts. Release idle graphics resources without forcing shells out of RAM.
- Reload settings on file changes and save changed recovery layouts in the background.
- Handle a missing registry key when installing Azure for the first time.

## 0.1.0

- Run Windows shells in tabs and split panes with native text rendering.
- Initialise the console title so Command Prompt opens without a startup diagnostic.
- Share untouched rows, shrink history slots and reuse formatting across interleaved output.
- Speed up live Find and highlighting across large histories.
- Share graphics resources across windows and compact repetitive and densely coloured history.
- Reclaim expired links, combining sequences and deleted Kitty animation frames.
- Check for updates on request from the new-tab menu or command palette.
- Remove local build paths from release packages and previews.
- Add PhoenixxLabs setup for Windows x64 with optional Azure and desktop shortcuts.
- Compact scrollback, bound resize allocations and defer alternate screen allocation.
- Release idle graphics resources for hidden or minimised windows and recreate them on demand.
- Stream Cloud Shell output with bounded buffering.
- Import Azure Cloud Shell profiles and activate them with the optional wt-azure.exe connector.
- Keep unreadable settings intact and stage settings and layout replacements before saving.
- Pass child arguments through without interpreting them as terminal diagnostic options.
- Close benchmark windows before their console worker threads shut down.
- Embed the Windows manifest and link the MSVC runtime statically on x64.
- Add locked workspace checks, a portable x64 archive, checksums and dependency notices.
- Apply the Phoenixx non-commercial and commercial licensing model to first-party code.
