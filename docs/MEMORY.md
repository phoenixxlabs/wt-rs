# Windows x64 memory measurements

The largest avoidable allocation was scrollback. Even a short line used
28 bytes per terminal cell across the entire width. At 120 columns and
20,000 rows, that is about 64 MiB per pane before row and allocator overhead.
Resizing could temporarily hold several copies.

Visible rows keep their editable cells. History stores UTF-8 text with
style, hyperlink, width and grapheme information as needed. Dense rows
can keep their original form. Resizing streams into bounded history.
The alternate screen is allocated on demand. The optional Azure helper
streams output through a bounded buffer.

## Emulator process

Windows 11 Pro build 26300. Median private MiB across three release runs
per build, each case in its own process. Peak covers fill, search, selection
and five resizes of the first pane, sampled every 5 ms. Sampling can miss
short spikes. These cases exclude shell processes and graphics.

| Workload | Before | After |
| --- | ---: | ---: |
| 64 idle terminal models | 19.01 | 10.18 |
| 100,000 short lines at 240 columns | 141.54 | 3.57 |
| Short lines, peak through resize | 414.39 | 3.94 |
| 100,000 plain lines at 120 columns | 72.35 | 4.74 |
| ANSI colours and links | 72.35 | 7.75 |
| Unicode, combining marks and emoji | 72.35 | 8.55 |
| Wrapped CJK | 49.13 | 7.34 |
| Three million characters without newlines | 72.09 | 5.03 |
| Continuous output, peak through resize | 251.49 | 7.05 |
| Eight full histories at 120 columns | 562.54 | 30.15 |
| Eight histories, peak through resize | 627.54 | 33.01 |

In Windows 11 Enterprise Sandbox build 26100, one independent run of
the eight-history case went from 562.10 to 29.76 MiB. Each populated
terminal retained 20,000 history rows before resizing. All 21 records
matched between builds, including hashes of the first pane before and
after resizing, search counts and selection lengths.

Plain text ingestion fell from 116 to 88 ms. Eight-pane fill fell from
295 to 182 ms. Wrapped CJK ingestion rose from 73 to 85 ms per 20,000
long lines. Its search and selection took 19 instead of 16 ms, while
resize fell from 56 to 41 ms. Decoding compact rows has a CPU cost.

## Windows application

In the hidden window test with eight shells and two successive floods of
roughly 100,000 lines into one narrow pane, wt.exe private memory went
from 10.8 to 7.2 MiB. Both floods ended at the same usage with 20,000
rows retained. These figures exclude child shells.

Graphics can dominate a rendered window. With idle memory management
enabled, a hidden or minimised window releases the Direct2D target and
factory after inactivity. In three 240 x 60 frame benchmarks, median
private memory fell from 58.1 MiB after painting to 12.5 MiB idle and
returned to 46.1 MiB after resuming. The original single run stayed at
95.5 MiB idle. Driver allocations vary. Visible windows keep their target.
The test checked resumed painting, without measuring first-frame latency.

## Reproduce

Use Python with psutil and a Windows x64 release build. For comparisons,
keep the same stress example in both source trees.

```powershell
cargo build --release --locked -p wt
cargo build --release --locked -p wt-term --example stress
python scripts/stress-memory.py target/release/examples/stress.exe
$env:WT_RS_NO_TRIM = '1'
target/release/wt.exe --framebench | Out-Host
target/release/wt.exe --memtest --flood "$PWD\flood.txt" | Out-Host
```

Use a text file with 100,000 short lines for the flood. The Azure flood
test uses synthetic data and does not exercise a live Cloud Shell session.
