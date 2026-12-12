"""Read-only checks for publishable source, Git identities and Windows packages."""

import argparse
import hashlib
import os
from pathlib import Path
import re
import subprocess
import zipfile

ROOT = Path(__file__).resolve().parents[1]
DIST = ROOT / "dist"
CONTACT = b"phoenixx@phoenixxlabs.com"
ALLOWED = {CONTACT, b"example.org@a.console.azure.com", b"noreply@github.com"}
EMAIL = re.compile(rb"[\w.+%-]+@[\w.-]+\.[a-z]{2,}\b")
HOME = re.compile(rb"(?:[a-z]:/+[u]sers/+|/[h]ome/|/[u]sers/)(?!me/|public/|example/)[^/\s]+/")
FORBIDDEN = {".swp", ".log", ".pdb", ".dmp", ".pem", ".key", ".pfx", ".p12", ".zip", ".exe", ".pyc"}
LOCAL = [str(ROOT), os.environ.get("USERPROFILE"), os.environ.get("CARGO_HOME"), os.environ.get("RUSTUP_HOME")]


def require(ok, message):
    if not ok:
        raise SystemExit(message)


def inspect(name, data):
    # Also check UTF-16 Windows resources without printing matched private text.
    text = data.replace(b"\0", b"").lower().replace(b"\\", b"/")
    require(not HOME.search(text), f"{name}: user directory")
    for path in LOCAL:
        if path and len(path) > 5:
            require(path.lower().replace("\\", "/").encode() not in text, f"{name}: local build path")
    if not name.endswith(".exe"):
        for address in EMAIL.findall(text):
            require(address in ALLOWED or address.endswith(b"@users.noreply.github.com"), f"{name}: review email")


def git(*args):
    return subprocess.check_output(["git", *args], cwd=ROOT)


def source():
    files = git("ls-files", "--cached", "--others", "--exclude-standard", "-z").decode().split("\0")
    for name in filter(None, files):
        path = ROOT / name
        require(path.suffix.lower() not in FORBIDDEN and not path.name.startswith(".env"), f"Private file: {name}")
        inspect(name, path.read_bytes())
    print(f"Checked {len(files)-1} source files.")


def history():
    records = git("log", "--all", "--format=%H%x00%ae%x00%ce%x00%B%x00").split(b"\0")
    for i in range(0, len(records)-1, 4):
        commit, author, committer, message = records[i:i+4]
        name = commit.strip().decode()[:12]
        for email in (author, committer):
            require(email.lower() in {CONTACT, b"noreply@github.com"} or
                    email.lower().endswith(b"@users.noreply.github.com"), f"{name}: review Git identity")
        inspect(name, message)
    print(f"Checked {len(records)//4} commit identities and messages.")


def packages():
    setup = (DIST / "wt-rs-setup.exe").read_bytes()
    inspect("wt-rs-setup.exe", setup)
    seen = set()
    for line in (DIST / "SHA256SUMS").read_text(encoding="ascii").splitlines():
        digest, name = line.split()
        require(Path(name).name == name and name not in seen, "Invalid package name")
        seen.add(name)
        path = DIST / name
        require(hashlib.sha256(path.read_bytes()).hexdigest() == digest, f"{name}: checksum mismatch")
        if name == "wt-rs-setup.exe":
            continue
        with zipfile.ZipFile(path) as archive:
            for entry in archive.infolist():
                data = archive.read(entry)
                inspect(entry.filename, data)
                if entry.filename.endswith(".exe"):
                    require(data in setup, f"{name}: executable differs from setup")
    require(len(seen)==3 and "wt-rs-setup.exe" in seen, "Unexpected release asset list")
    print("Checked setup, archive contents and SHA-256 digests.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--packages", action="store_true")
    parser.add_argument("--history", action="store_true")
    args = parser.parse_args()
    if args.packages:
        packages()
    else:
        source()
        if args.history:
            history()
