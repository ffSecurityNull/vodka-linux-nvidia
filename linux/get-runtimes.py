#!/usr/bin/env python3
"""Download and verify VODKA's Windows runtimes on Linux.

The Linux twin of scripts/get-runtimes.ps1: it reads the runtime list (URLs,
archive digests and the SHA-256 of every file) from that script itself, so
both stay in step, and installs the files beside vodka.exe exactly as the
PowerShell script does. Authenticode signatures cannot be checked on Linux;
every file is still pinned by its SHA-256.

    python3 linux/get-runtimes.py --destination ~/.local/share/vodka/vodka
    python3 linux/get-runtimes.py --components DLSS,Streamline,MFG,FSR,SDL3
    python3 linux/get-runtimes.py --list
"""

from __future__ import annotations

import argparse
import hashlib
import io
import os
import re
import sys
import tempfile
import urllib.request
import zipfile
from pathlib import Path

# MFG (MFG-Unlocker) is left out: under Proton it fails and crashes the NVIDIA
# driver, and the Linux launcher never loads it. It can still be asked for by name.
DEFAULT = ["DLSS", "Streamline", "FSR", "XeSS", "SDL3"]
# D3D12 (the Agility SDK) is only read by Windows' D3D12 loader; vkd3d-proton
# ignores it. It can still be asked for by name.
USER_AGENT = "VODKA-Linux-get-runtimes/1.0"


def parse_ps1(text: str) -> dict[str, dict]:
    """The `$runtimes = @{ ... }` table of get-runtimes.ps1."""
    variables = dict(re.findall(r"^\$(\w+)\s*=\s*'([^']*)'", text, re.M))

    def expand(value: str) -> str:
        value = value.strip()
        if value.startswith("$"):
            return variables[value[1:]]
        if value.startswith('"') and value.endswith('"'):
            return re.sub(r"\$(\w+)", lambda m: variables[m.group(1)], value[1:-1])
        return value.strip("'")

    start = text.index("$runtimes = @{")
    runtimes: dict[str, dict] = {}
    current: dict | None = None
    depth = 0
    for line in text[start:].splitlines()[1:]:
        stripped = line.strip()
        if depth == 0:
            match = re.match(r"(\w+)\s*=\s*@\{", stripped)
            if match:
                current = {"Files": []}
                runtimes[match.group(1)] = current
                depth = 1
                continue
            if stripped == "}":
                break
            continue
        if stripped.startswith("Files = @("):
            depth = 2
            continue
        if depth == 2:
            if stripped == ")":
                depth = 1
                continue
            file = re.match(r"\(New-RuntimeFile\s+'([^']+)'\s+'([0-9A-Fa-f]{64})'(?:\s+'([^']+)')?\)", stripped)
            if file:
                name, sha, source = file.groups()
                current["Files"].append({"name": name, "sha256": sha.lower(), "source": source or name})
            continue
        if stripped == "}":
            depth = 0
            current = None
            continue
        field = re.match(r"(\w+)\s*=\s*(.+)$", stripped)
        if field and current is not None:
            current[field.group(1)] = expand(field.group(2))
    return runtimes


def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def file_sha256(path: Path) -> str | None:
    try:
        with path.open("rb") as handle:
            return hashlib.file_digest(handle, "sha256").hexdigest()
    except FileNotFoundError:
        return None


def fetch(url: str) -> bytes:
    if not url.startswith("https://"):
        raise RuntimeError(f"refusing a non-HTTPS download: {url}")
    request = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
    with urllib.request.urlopen(request, timeout=120) as response:
        if not response.geturl().startswith("https://"):
            raise RuntimeError(f"redirected away from HTTPS: {response.geturl()}")
        return response.read()


def install(name: str, runtime: dict, destination: Path) -> None:
    folder = destination / runtime["Folder"] if runtime.get("Folder") else destination
    missing = [f for f in runtime["Files"] if file_sha256(folder / f["name"]) != f["sha256"]]
    label = runtime.get("Label", name)
    if not missing:
        print(f"{label} is already verified in '{folder}'.")
        return
    print(f"Downloading {label}...")
    staged: dict[str, bytes] = {}
    if runtime.get("Archive"):
        archive = fetch(runtime["Archive"])
        if sha256(archive) != runtime["ArchiveSha256"].lower():
            raise RuntimeError(f"{label} archive failed verification")
        with zipfile.ZipFile(io.BytesIO(archive)) as zf:
            for file in missing:
                try:
                    staged[file["name"]] = zf.read(file["source"])
                except KeyError:
                    raise RuntimeError(f"the archive does not contain '{file['source']}'") from None
    else:
        for file in missing:
            staged[file["name"]] = fetch(f"{runtime['Base']}/{file['source']}")
    for file in missing:
        if sha256(staged[file["name"]]) != file["sha256"]:
            raise RuntimeError(f"{file['name']} failed SHA-256 verification")
    # Only verified files are written, each atomically.
    for file in missing:
        target = folder / file["name"]
        target.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.NamedTemporaryFile(dir=target.parent, delete=False) as part:
            part.write(staged[file["name"]])
        os.chmod(part.name, 0o644)
        os.replace(part.name, target)
    print(f"Verified runtime files are in '{folder}'.")


def main() -> int:
    here = Path(__file__).resolve().parent
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--destination", type=Path, default=Path.home() / ".local/share/vodka/vodka",
                        help="folder containing vodka.exe (default: %(default)s)")
    parser.add_argument("--components", default=",".join(DEFAULT),
                        help="comma-separated runtimes (default: %(default)s)")
    parser.add_argument("--script", type=Path,
                        help="get-runtimes.ps1 to read (default: beside vodka.exe, else this checkout's)")
    parser.add_argument("--list", action="store_true", help="list the runtimes and exit")
    args = parser.parse_args()

    candidates = [args.script] if args.script else [args.destination / "scripts/get-runtimes.ps1",
                                                     here.parent / "scripts/get-runtimes.ps1"]
    script = next((p for p in candidates if p and p.is_file()), None)
    if not script:
        print("get-runtimes.ps1 was not found (extract the full vodka-win64.zip).", file=sys.stderr)
        return 2
    runtimes = parse_ps1(script.read_text(encoding="utf-8-sig"))
    if args.list:
        for name, runtime in runtimes.items():
            print(f"{name:11} {runtime.get('Label', '')}  ({len(runtime['Files'])} files)")
        return 0
    if not (args.destination / "vodka.exe").is_file():
        print(f"warning: no vodka.exe in {args.destination}", file=sys.stderr)
    failures = 0
    for name in dict.fromkeys(c.strip() for c in args.components.split(",") if c.strip()):
        if name not in runtimes:
            print(f"Unknown runtime '{name}'. Known: {', '.join(runtimes)}", file=sys.stderr)
            failures += 1
            continue
        try:
            install(name, runtimes[name], args.destination)
        except Exception as error:  # noqa: BLE001 - report and go on with the others
            print(f"{runtimes[name].get('Label', name)}: {error}", file=sys.stderr)
            failures += 1
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
