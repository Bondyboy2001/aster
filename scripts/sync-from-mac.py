#!/usr/bin/env python3
"""Copy the Mac's Aster library to this Linux machine, over `ssh mac`.

Brings documents, finished OCR pages, page edits and choices. One way: nothing
on the Mac is changed. The newer copy of a
file wins, and nothing is deleted here. A file that was copied once and then
deleted here stays deleted. The job queue, settings, the engines' connections
and the record of saved notes stay each machine's own: a copied queue would
convert everything twice.

Run by the user timer `aster-sync`; safe to run by hand at any time.
"""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import urllib.request

HOST = os.environ.get("ASTER_SYNC_HOST", "mac")
SSH = os.environ.get("ASTER_SYNC_SSH", "ssh -o BatchMode=yes -o ConnectTimeout=8 -o ServerAliveInterval=15")
SOURCE = "Library/Application Support/aster/"
DATA = Path(os.environ.get("ASTER_HOME") or Path.home() / ".local/share/aster")
STATE = Path(os.environ.get("ASTER_SYNC_STATE") or Path.home() / ".local/state/aster")
URL = f"http://127.0.0.1:{os.environ.get('ASTER_PORT', '7070')}"
SERVICE = os.environ.get("ASTER_SYNC_SERVICE", "aster.service")
FOLDERS = ["docs", "pages", "edits", "choices", "versions", "text-layer"]
UNREACHABLE = 255  # ssh's own failure


def rsync(*args):
    r = subprocess.run(["rsync", "-e", SSH, "--timeout=60", *args], capture_output=True, text=True)
    if r.returncode == UNREACHABLE:
        print("The Mac isn't reachable; trying again later.")
        sys.exit(0)
    # 23/24: some files couldn't be read or vanished mid-copy (24 is a page being replaced).
    if r.returncode not in (0, 24):
        sys.exit(f"rsync failed ({r.returncode}): {r.stderr.strip()}")
    return r.stdout


def merge_docs(incoming):
    """Merge document details: both machines' models are kept, and the newer name."""
    changed = 0
    for file in sorted(incoming.glob("docs/*.json")):
        here = DATA / "docs" / file.name
        if not here.with_suffix(".pdf").is_file():
            continue
        new = json.loads(file.read_bytes())
        if here.is_file():
            old = json.loads(here.read_bytes())
            first, second = (new, old) if new["addedAt"] > old["addedAt"] else (old, new)
            models = list(dict.fromkeys(first.get("models", []) + second.get("models", [])))
            new = {**first, **({"models": models} if models else {})}
            if new == old:
                continue
        temp = here.with_suffix(".json.sync")
        temp.write_text(json.dumps(new, indent=2, ensure_ascii=False))
        temp.replace(here)
        changed += 1
    return changed


def restart_when_idle(flag):
    """The server keeps what it has read in memory, so it only sees copied files after a restart."""
    try:
        with urllib.request.urlopen(f"{URL}/api/docs", timeout=10) as r:
            if any(d["running"] for d in json.load(r)):
                print("Aster is converting; restarting it next time.")
                return
    except OSError:
        pass  # not running: starting it is enough
    subprocess.run(["systemctl", "--user", "restart", SERVICE], check=True)
    flag.unlink()
    print("Restarted Aster to show what was copied.")


def main():
    STATE.mkdir(parents=True, exist_ok=True)
    DATA.mkdir(parents=True, exist_ok=True)
    manifest, flag = STATE / "synced-files", STATE / "restart-needed"
    seen = set(manifest.read_text().splitlines()) if manifest.exists() else set()
    source = f"{HOST}:{SOURCE}"
    with tempfile.TemporaryDirectory() as temp:
        temp = Path(temp)
        gone = temp / "gone"
        gone.write_text("".join(f"/{f}\n" for f in sorted(seen) if not (DATA / f).exists()))
        rules = [f"--exclude-from={gone}", "--exclude=.staging", "--exclude=.DS_Store", "--exclude=*.tmp"]
        for name in FOLDERS:
            rules += [f"--include=/{name}/", f"--include=/{name}/**"]
        rules.append("--exclude=*")
        incoming = temp / "incoming"
        incoming.mkdir()
        # Documents' details are merged, not copied over.
        rsync("-rt", f"--exclude-from={gone}", "--include=/docs/", "--include=/docs/*.json", "--exclude=*", source, f"{incoming}/")
        # Set before copying, so files that arrive before a dropped connection are shown after the next run.
        pending = flag.exists()
        flag.touch()
        out = rsync("-rtp", "--update", "--out-format=%n", "--exclude=/docs/*.json", *rules, source, f"{DATA}/")
        copied = [f for f in out.splitlines() if f and not f.endswith("/")]
        merged = merge_docs(incoming)
        arrived = {f"docs/{p.name}" for p in incoming.glob("docs/*.json") if (DATA / "docs" / p.name).exists()}
    if not (copied or merged or pending):
        flag.unlink()
    seen |= set(copied) | arrived
    manifest.write_text("".join(f"{f}\n" for f in sorted(seen)))
    print(f"Copied {len(copied)} files; updated {merged} documents' details.")
    if flag.exists():
        restart_when_idle(flag)


main()
