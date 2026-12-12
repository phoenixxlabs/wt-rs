import ctypes
import time
from ctypes import wintypes as W

k = ctypes.WinDLL("kernel32", use_last_error=True)
H = ctypes.WINFUNCTYPE(W.BOOL, W.DWORD)


def handler(ev):
    print(
        {0: "got CTRL_C", 1: "got CTRL_BREAK"}.get(ev, "got event %d" % ev), flush=True
    )
    return True


cb = H(handler)
k.SetConsoleCtrlHandler(cb, True)
print("armed", flush=True)
for _ in range(60):
    time.sleep(0.1)
print("timeout", flush=True)
