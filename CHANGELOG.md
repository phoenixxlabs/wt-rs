# Changelog

## Unreleased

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
