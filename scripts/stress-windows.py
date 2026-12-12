"""Measure wt.exe and its shell descendants separately. Use a release build."""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile

import psutil


def run(exe, args, windows=False, cpu=False, mixed=False):
    with tempfile.TemporaryDirectory() as root:
        env = dict(os.environ, APPDATA=root, WT_RS_NO_TRIM="1", WT_RS_BENCH_SAMPLE="1")
        for name, enabled in (("WT_RS_BENCH_MIXED", mixed), ("WT_RS_BENCH_WINDOWS", windows), ("WT_RS_SOFTWARE_RENDER", cpu)):
            env.pop(name, None)
            if enabled:
                env[name] = "1"
        with subprocess.Popen([exe, *args], env=env, cwd=root, stdout=subprocess.PIPE, text=True) as proc:
            parent = psutil.Process(proc.pid)
            for line in proc.stdout:
                print(line.rstrip(), flush=True)
                if "peak WS" not in line:
                    continue
                try:
                    shells = parent.children(recursive=True)
                    total = sum(p.memory_info().private for p in shells)
                    print(f"  {len(shells)} children {total/2**20:.2f} MiB private, "
                          f"host {parent.num_handles()} handles and {parent.num_threads()} threads", flush=True)
                except psutil.NoSuchProcess:
                    print("  process exited during sampling")
            if proc.wait():
                raise RuntimeError(f"benchmark failed: {args}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument("--mode", choices=["windows", "frame", "flood", "mixed"], default="windows")
    parser.add_argument("--cpu", action="store_true")
    options = parser.parse_args()
    path = options.exe.resolve()
    if options.mode == "flood":
        with tempfile.TemporaryDirectory() as temp:
            flood = Path(temp) / "output.txt"
            flood.write_bytes((b"x"*78+b"\r\n") * 100_000)
            run(path, ["--memtest", "--flood", str(flood)], cpu=options.cpu)
    else:
        multi = options.mode in ("windows", "mixed")
        run(path, ["--memtest" if multi else "--framebench"], multi, options.cpu, mixed=options.mode == "mixed")
