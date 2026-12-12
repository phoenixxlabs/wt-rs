# Contributing to wt-rs

Use Windows x64, stable MSVC Rust, the C++ build tools and a Windows SDK.
Install Python 3 on PATH for the mouse and Ctrl+Break fixtures.
Install rustfmt and Clippy with `rustup component add rustfmt clippy`.

```powershell
python scripts/check-privacy.py --history
cargo fetch --locked
cargo fmt --all --check
cargo clippy --workspace --locked --release --all-targets -- -D warnings
cargo build --workspace --locked --release --examples
cargo test --workspace --locked --release -- --test-threads=1
.\scripts\package-release.ps1
.\scripts\measure-memory.ps1
```

Keep unused features lazy, bound scrollback and image allocations, and avoid
duplicating pane state. Compare private bytes before and after changes to
memory use. Keep settings and sessions recoverable when writes fail. For UI
changes, check light and dark schemes, keyboard focus and mixed DPI.

Add a regression test at the smallest useful layer. Compare console behaviour
against Windows using the same commands, keystrokes, dimensions and timing.
Optional shell cases need the relevant executable. Set `WT_CMDRS` or
`WT_PWSH7` to an explicit path when testing a separate build. Record any
skipped scenarios. See [Architecture](docs/ARCHITECTURE.md) and
[Release checks](docs/RELEASE.md).

Use a GitHub noreply address to keep your personal email private.
Use short imperative commit subjects, one logical change per commit and a
signed-off-by line. Review generated changes, describe substantial AI assistance
in the pull request and update [Unreleased](CHANGELOG.md#unreleased).
Read [Security](SECURITY.md) before sending a report.

## Licensing of contributions

wt-rs is dual-licensed: free under PolyForm Noncommercial 1.0.0 and
paid under a commercial licence (see [COMMERCIAL-LICENSE.md](COMMERCIAL-LICENSE.md)).
To keep that possible, by submitting a contribution you confirm that:

1. you wrote it, or have the right to submit it;
2. you grant the maintainer a perpetual, worldwide, non-exclusive,
   royalty-free, irrevocable licence to use, modify, sublicense and
   distribute your contribution under the project's licences, including
   commercial licences;
3. you keep the copyright in your contribution.

Add a `Signed-off-by:` line to your commits (`git commit -s`) to confirm this.
