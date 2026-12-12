# Changelog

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
