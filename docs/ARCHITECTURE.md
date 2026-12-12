# Architecture

## Source map

| Crate | Responsibility | Start reading |
| --- | --- | --- |
| wt | Win32 windows, tab and pane lifetime, input, Direct2D and DirectWrite | main.rs, wnd.rs, app.rs, pane.rs, render.rs |
| wt-azure | Optional standalone Azure Cloud Shell client, WinHTTP and VT stream | main.rs, cloud.rs, http.rs, console.rs |
| wt-config | JSON with comments, profile detection, shortcuts and imports | lib.rs, storage.rs, profiles.rs, keys.rs, migrate.rs |
| wt-vt | Streaming terminal escape parser | lib.rs |
| wt-term | Screen cells, scrollback, reflow, selection and inline images | term.rs, grid.rs, kitty.rs, sixel.rs |
| wt-conpty | Child process and pseudoconsole lifetime, backend selection | lib.rs |
| wt-condrv | In-process console server, input editing and console API handling | server.rs, router.rs, cooked.rs, term_host.rs |

Each row refers to files in `crates/<crate>/src`.

## From a keypress to a frame

The window dispatches input through events.rs. Bindings can consume a key
as an application action. Otherwise the focused pane passes input to its
console. In the native path, the console server translates console API
requests into terminal operations. In the Windows ConPTY path, output bytes
feed the VT parser. The terminal owns the grid and scrollback. The renderer
uses that state to paint the visible area, selection and cursor.

One UI process can own several windows. A detached tab keeps its running
panes. session.rs serialises the split tree separately from the live shell.
storage.rs stages settings and session replacements beside the destination
and flushes the staged file before renaming it.

## Compatibility boundaries

The portable package uses the built-in server or Windows ConPTY. A developer
can opt into the separately obtained Microsoft ConPTY pair with
`WT_RS_NATIVE_CONSOLE=0` and `WT_RS_BUNDLED_CONPTY=1`. Keep both files
beside the executable. The optional pair and local reference sources in
vendor are excluded from release archives. Default-terminal handoff is a
separate Windows integration. Test it only in a disposable Windows VM.
