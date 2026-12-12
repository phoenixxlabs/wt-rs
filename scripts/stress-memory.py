"""Run the Rust stress example and sample private bytes without trimming working sets."""

import argparse
from pathlib import Path
import os
import subprocess
import threading
import time
import psutil


def measure(exe, case):
    with subprocess.Popen(
        [exe, case],
        stdout=subprocess.PIPE,
        text=True,
        env=dict(os.environ, WT_RS_NO_TRIM="1"),
    ) as child:
        p = psutil.Process(child.pid)
        peak = 0

        def sample():
            nonlocal peak
            while child.poll() is None:
                try:
                    peak = max(peak, p.memory_info().private)
                except psutil.NoSuchProcess:
                    break
                time.sleep(0.005)

        monitor = threading.Thread(target=sample)
        monitor.start()
        for line in child.stdout:
            if line.startswith(("digest", "search ")):
                print(case, line.strip(), flush=True)
            else:
                mem = p.memory_info()
                print(
                    case,
                    line.strip(),
                    f"private={mem.private / 2**20:.2f} rss={mem.rss / 2**20:.2f} peak={peak / 2**20:.2f}",
                    flush=True,
                )
        monitor.join()
        if child.wait():
            raise RuntimeError(case)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument(
        "cases",
        nargs="*",
        default=[
            "short",
            "plain",
            "colour",
            "unicode",
            "wrap",
            "continuous",
            "multi",
            "idle", "sparse",
            "images", "glyphs", "repeat", "logs", "dense", "rainbow", "links", "fleet",
        ],
    )
    args = parser.parse_args()
    for case in args.cases:
        measure(args.exe.resolve(), case)
