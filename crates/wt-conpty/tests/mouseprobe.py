import ctypes
import sys
from ctypes import wintypes as W

k = ctypes.WinDLL("kernel32", use_last_error=True)


class COORD(ctypes.Structure):
    _fields_ = [("X", ctypes.c_short), ("Y", ctypes.c_short)]


class MOUSE(ctypes.Structure):
    _fields_ = [
        ("pos", COORD),
        ("buttons", W.DWORD),
        ("ctrl", W.DWORD),
        ("flags", W.DWORD),
    ]


class KEY(ctypes.Structure):
    _fields_ = [
        ("down", W.BOOL),
        ("rep", W.WORD),
        ("vk", W.WORD),
        ("sc", W.WORD),
        ("ch", W.WCHAR),
        ("ctrl", W.DWORD),
    ]


class U(ctypes.Union):
    _fields_ = [("mouse", MOUSE), ("key", KEY), ("pad", ctypes.c_byte * 16)]


class REC(ctypes.Structure):
    _fields_ = [("type", W.WORD), ("u", U)]


k.GetStdHandle.restype = W.HANDLE
h = W.HANDLE(k.GetStdHandle(-10))
mode = W.DWORD()
k.GetConsoleMode(h, ctypes.byref(mode))
off = len(sys.argv) > 1 and sys.argv[1] == "off"
ok = k.SetConsoleMode(
    h, 0x80 if off else 0x10 | 0x80
)  # ENABLE_MOUSE_INPUT | ENABLE_EXTENDED_FLAGS (quick edit off)
k.GetConsoleMode(h, ctypes.byref(mode))
print("ready mode=%#x set=%s" % (mode.value, bool(ok)), flush=True)
rec = (REC * 1)()
n = W.DWORD()
seen = 0
while seen < 7:
    if not k.ReadConsoleInputW(h, rec, 1, ctypes.byref(n)):
        raise ctypes.WinError(ctypes.get_last_error())
    r = rec[0]
    if r.type == 2:
        m = r.u.mouse
        print(
            "MOUSE x=%d y=%d btn=%#x ctrl=%#x flags=%#x"
            % (m.pos.X, m.pos.Y, m.buttons, m.ctrl, m.flags),
            flush=True,
        )
        seen += 1
    elif r.type == 1 and r.u.key.down:
        print("KEY vk=%#x ch=%r" % (r.u.key.vk, r.u.key.ch), flush=True)
        if r.u.key.ch == "q":
            break
print("done", flush=True)
