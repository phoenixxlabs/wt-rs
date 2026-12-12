# Windows x64 memory measurements

## Large screens and live Find against 4e1ed96

The baseline and updated Windows x64 release builds used the same workload
drivers with working-set trimming disabled. Each emulator case ran in its
own process. These are single-run private committed MiB, excluding shells
and GPU memory. The model cases have no windows, renderers or child processes.

| Workload | Windows 11 host before / after | Enterprise Sandbox before / after |
| --- | ---: | ---: |
| 64 idle models, 160 x 30 | 10.17 / 1.58 | 9.79 / 1.18 |
| 128 idle models, 320 x 90 | 109.18 / 3.00 | 108.77 / 2.60 |
| 128 models after resizing with a prompt and alternate status screen | 250.30 / 6.44 | 250.16 / 6.05 |
| 32 models with 20,000 history rows each | 30.38 / 26.80 | 29.96 / 26.41 |
| Wrapped wide text | 5.01 / 3.68 | 5.04 / 3.25 |
| 180,000 unique links through one model | 16.32 / 16.61 | 16.01 / 15.92 |

Each screen shares untouched rows until their first write. Populated rows
still hold full cells. The history deque now stores live row buffers by
pointer, keeping each x64 slot within 32 bytes. Up to eight prior rows can
supply matching immutable formatting or text. A row never references a
chain of earlier edits. Unique links still need individual destinations.

All 42 digest and search records from 17 scenarios matched within each
environment. The digest covers cells, wraps, row range and cursor state
before and after resizing. The separate link and combining tests retained
all 20,029 expected values each. Deleted animations left zero entries.

Median fill times in milliseconds from four alternating runs per build
were 698 / 650 for 32 histories, 97 / 94 for plain text, 299 / 295 for
links, 93.5 / 95 for Unicode, 137 / 132 for changing colours and 88 / 82 for
wrapped lines. Small differences can vary under load.

### Five million lines with Find open

The hidden Windows terminal fed 200 batches of 25,000 lines directly to the
emulator. Each batch mixed ANSI styles, unique OSC 8 links, CJK, emoji,
combining marks and long ASCII records. Each search had to return 20,000
hits. The renderer painted four frames after each search. Median values
across batches on build 26300 follow. Drawing and presenting are timed
separately. This measures the terminal, excluding shell and PTY throughput.

| Measurement | Baseline | Updated |
| --- | ---: | ---: |
| Search refresh, ms | 20.64 | 7.55 |
| CPU draw per frame, ms | 43.19 | 0.59 |
| EndDraw / present per frame, ms | 2.65 | 2.57 |
| Private MiB while active | 81.11 | 76.59 |

Find reuses result and scratch buffers. Eligible ASCII rows are read directly
from history. Complex rows still use the full grapheme and column mapping.
The renderer locates each row in the sorted results and advances through
overlapping hits once as it paints.

A separate 2,000-batch run with the updated build processed 50 million
lines and painted 8,000 measured frames. Private memory sampled after
each batch ranged from 75.71 to 78.05 MiB. The first 100 batches had a
median of 76.46 MiB and the final 100 had a median of 76.91 MiB.
Sampling can miss transient peaks. This run cannot rule out slower leaks.

### Real shells and the remaining graphics cost

With eight cmd.exe sessions in four tabs, the unpainted process used
4.8 / 3.7 MiB. The updated shell descendants added 53.88 MiB. Two
100,000-line floods through one shell left the host at 5.9 / 5.3 MiB
and both builds retained the full 20,000 history rows.

A separate three-cycle paint test measured 66.0 / 65.9 MiB for the first
window and 112.6 / 111.2 MiB for eight. The updated process fell to 56.8
MiB when all eight hidden windows went dormant. Immediately after closing
seven windows in cycle three it still used 109.7 MiB, versus 108.9 before.
The shared graphics resources remain a cost while the renderer is active.

To reproduce the mixed test after building the release executable, run

~~~powershell
$env:WT_RS_BENCH_BATCHES = '200'
python scripts/stress-windows.py target/release/wt.exe --mode mixed
~~~

## Extended stress run against f6fad18

These results measure the additional savings over the first round of changes
documented below. Windows 11 Pro build 26300, x64 release, idle working-set
trimming disabled. Values are private committed MiB. Resident pages, dedicated
GPU memory and allocations in other processes are separate measurements.

### Where the memory goes

| Stage | Baseline | Updated |
| --- | ---: | ---: |
| One hidden terminal before painting | 3.0 | 3.0 |
| One painted 120 × 30 window | 65.4 | 65.7 |
| Eight painted windows in one process | 248.2 | 112.4 |
| Eight hidden windows after inactivity | 172.2 | 59.4 |
| Eight windows after resuming paint | 184.4 | 75.3 |
| After closing seven windows in cycle three | 221.4 | 110.6 |

This is one matched pair of hidden-window runs on the host. Repeated
paint, close, and reopen cycles left the updated process at 113.0 MiB
with eight targets in cycle three. Direct2D now shares its factory on
the UI thread while keeping a distinct render target for each window.
The eight-window sample dropped from 302 to 57 threads and 1,549 to 513
handles. The first painted window still costs about 63 MiB above the
unpainted host. This delta includes driver, render targets, font and UI
initialisation. It is not a measurement of dedicated GPU memory.
The driver can keep allocations after windows close.

In a separate unpainted test with eight cmd.exe shells, the host used
4.7 MiB and descendants used 53.9 MiB. The host reached 5.8 MiB after
two floods of 100,000 lines into one pane. Full history stayed enabled.
Software rendering remains optional. In the 240 × 60 comparison it used
33.1 MiB after painting but took 62.5 ms to build a dense colour frame
versus 24.2 ms in a GPU run. Timing varies with CPU load and drivers.
The final GPU run used 58.4 MiB after painting and 11.9 MiB after the
hidden window went idle. Resuming paint brought it to 48.9 MiB.

### Emulator workloads

Median of three fresh processes per build on the host. All nonempty text
tests retain 20,000 history rows per pane. Each run also searches, selects,
resizes the first pane five times, then clears history. The peak column is
sampled every 5 ms through resize and may miss short spikes.

| Workload | Before | After | Peak before / after |
| --- | ---: | ---: | ---: |
| 32 panes of fixed-format logs | 116.40 | 30.38 | 120.49 / 33.96 |
| Eight panes of coloured logs | 45.55 | 9.11 | 47.20 / 9.99 |
| Eight plain histories | 30.09 | 9.10 | 32.66 / 11.36 |
| Dense repeated colour gradient | 72.54 | 3.16 | 75.81 / 11.89 |
| Dense gradient with changing backgrounds | 72.51 | 16.24 | 75.79 / 42.71 |
| 180,000 distinct hyperlinks | 65.33 | 16.53 | 66.11 / 17.99 |
| 210,000 combining sequences | 28.87 | 9.03 | 29.89 / 10.24 |
| Unicode and emoji | 8.55 | 3.58 | 10.57 / 5.08 |
| Wrapped CJK | 7.41 | 5.54 | 9.28 / 8.63 |
| 64 idle models | 10.18 | 10.18 | — |
| After deleting 80 eight-frame Kitty animations | 164.55 | 1.84 | — |

The Windows 11 Enterprise Sandbox run on build 26100 reproduced the
32-pane reduction from 116.02 to 29.95 MiB and the deleted-animation
reduction from 164.18 to 1.43 MiB. All 36 digest and search records in
the 12 unchanged text workloads matched on both systems. Two workloads
intentionally differ. The old tables filled up and returned only 0 valid
links and 3,550 valid combined glyphs among the last 20,029 rows. The
updated build returned all 20,029 in each test.

The 32-pane median fill fell from 830 to 707 ms. Link ingestion rose
from 290 to 302 ms. After clear, the 32-pane process fell to 5.02 MiB.
Some small workloads retain more heap pages after clear, including
continuous output at 3.72 versus 1.82 MiB.

### Live Rust allocations

The separate heap example counts requested allocation sizes and drops
the grids separately from other model state. It excludes allocator slack,
thread stacks, Windows libraries, the renderer and shells. Its timing is
not comparable with the uninstrumented runs.

* Across 12 rounds of 32 × 22,000 lines (8,448,000 total), the last full
  models held 27.61 MiB, of which 27.53 MiB was grid storage. The first
  full models held the same amount to two decimal places. Between rounds
  the live models used 3.19 MiB. After destruction the counter returned
  to the starting level.
* Similar ASCII records share an immutable template with at most eight
  changed bytes stored inline. The template never references a previous
  template. Unrelated text uses independent storage. Eight histories of
  random ASCII used 22.14 MiB of grid allocations versus 25.40 MiB before.
* The link workload used 2.68 MiB for the grid and 7.68 MiB for other
  model allocations, primarily link strings and their index. Previously
  non-grid allocations were 56.51 MiB. Both screens and the current link
  are traced before unused table entries are recycled.
* Explicit image deletion now frees unused animation frames. Cached
  render bitmaps hold weak references to their source and expire on the
  next paint after deletion. Live animations still require their frames.

### Repeat the extended tests

Use an isolated target directory and Python with psutil. To compare old
code, copy the same two examples into the old checkout before building.
The window comparison also needs the same selftest instrumentation.

```powershell
cargo build --release --locked -p wt-term --examples
.\scripts\build-release.ps1
python scripts/stress-memory.py target/release/examples/stress.exe
python scripts/stress-memory.py target/release/examples/heap.exe fleet random links
python scripts/stress-windows.py target/release/wt.exe
python scripts/stress-windows.py target/release/wt.exe --mode flood
python scripts/stress-windows.py target/release/wt.exe --mode frame
python scripts/stress-windows.py target/release/wt.exe --mode frame --cpu
```

## First optimisation round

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
