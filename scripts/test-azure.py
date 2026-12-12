"""Exercise the two release ZIPs with isolated settings and no Azure account."""

import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import zipfile

DIST = Path(__file__).resolve().parents[1] / "dist"


def check(folder):
    base = folder / "terminal with spaces"
    addon = folder / "addon"
    for line in (DIST / "SHA256SUMS").read_text().splitlines():
        digest, name = line.split()
        archive = DIST / name
        assert hashlib.sha256(archive.read_bytes()).hexdigest() == digest
        if name == "wt-rs-setup.exe":
            continue
        with zipfile.ZipFile(archive) as package:
            package.extractall(addon if name.startswith("wt-azure-") else base)
    assert not (base / "wt-azure.exe").exists()
    assert not (addon / "wt.exe").exists()
    helper = addon / "wt-azure.exe"
    app = base / "wt.exe"
    env = dict(os.environ, APPDATA=str(folder), LOCALAPPDATA=str(folder))
    config = folder / "wt-rs" / "settings.json"
    source = folder / "sample.json"
    profile = {
        "name": "Team shell",
        "source": "Windows.Terminal.Azure",
        "tabTitle": "Remote",
    }
    source.write_text(
        json.dumps({"defaultProfile": "Team shell", "profiles": {"list": [profile]}})
    )

    def run(*args, expected=0):
        proc = subprocess.run(
            args, env=env, cwd=folder, capture_output=True, timeout=45
        )
        assert proc.returncode == expected, (proc.stdout, proc.stderr)
        return proc.stdout + proc.stderr

    migrate = [app, "--migrate-wt", "--from", source]
    assert b"Azure Cloud Shell" not in run(app, "--list-profiles")
    assert b"saved but inactive" in run(*migrate)
    assert not config.exists()
    config.parent.mkdir(exist_ok=True)
    config.write_text('{"profiles":[],"historySize":1234}')
    run(*migrate, "--apply")
    saved = json.loads(config.read_text())
    assert saved["historySize"] == 1234
    assert saved["profiles"][0]["commandline"] == "wt-azure.exe"
    assert saved["profiles"][0]["tabTitle"] == "Remote"
    assert saved["defaultProfile"] == saved["profiles"][0]["guid"]
    assert (config.parent / "settings.before-migration.json").is_file()
    installed = base / helper.name
    installed.write_bytes(helper.read_bytes())
    assert b"saved but inactive" not in run(*migrate, "--apply")
    assert len(json.loads(config.read_text())["profiles"]) == 1
    assert b"--shell" in run(installed, "--help")
    assert run(app, "--list-profiles").count(b"Team shell") == 1
    config.write_text('{"profiles":[]}')
    assert run(app, "--list-profiles").count(b"Azure Cloud Shell") == 1
    for key in ("ProgramFiles", "ProgramFiles(x86)", "ProgramW6432", "PATH"):
        env[key] = str(folder / "empty")
    assert b"Install Microsoft Azure CLI" in run(installed, "--check", expected=1)
    print(
        "Verified ZIPs, preview, inactive import, backup, activation, repeat import and offline CLI diagnostics."
    )


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        check(Path(tmp))
