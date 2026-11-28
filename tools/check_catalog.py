#!/usr/bin/env python3
"""Checks data/catalog.json against the publishers' servers.

    tools/check_catalog.py                 sizes and addresses of every entry
    tools/check_catalog.py --hash ID ...   also download these entries and
                                           compare their SHA-256

For every entry with direct addresses, at least one address must serve a
file of the size the catalog states, with support for ranges. For the
Windows entry, the hashes Microsoft lists on its download page must be the
ones in the catalog. A failure means the catalog has gone stale: a release
was replaced or moved, and the entry needs updating.

Nothing here runs in the app. The app itself only ever accepts a download
whose SHA-256 is in the catalog.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import sys
import urllib.error
import urllib.request
from pathlib import Path

CATALOG = Path(__file__).resolve().parent.parent / "data" / "catalog.json"
# What a desktop browser on Linux sends; Microsoft's page shows the ISO
# hashes only to something that looks like one.
BROWSER = "Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0"


def open_url(url: str, headers: dict[str, str]):
    request = urllib.request.Request(url, headers={"User-Agent": "BootPilot", **headers})
    return urllib.request.urlopen(request, timeout=60)


def remote_size(url: str) -> int:
    """The size of the file at `url`, asked for with a one-byte range."""
    with open_url(url, {"Range": "bytes=0-0"}) as response:
        if response.status != 206:
            raise ValueError(f"no range support (status {response.status})")
        return int(response.headers["Content-Range"].rsplit("/", 1)[1])


def sha256_of(url: str) -> str:
    digest = hashlib.sha256()
    with open_url(url, {}) as response:
        while chunk := response.read(1 << 20):
            digest.update(chunk)
    return digest.hexdigest()


def check_direct(entry: dict, with_hash: bool) -> list[str]:
    problems, working = [], None
    for url in entry["source"]["urls"]:
        try:
            size = remote_size(url)
        except (urllib.error.URLError, ValueError, KeyError, OSError) as error:
            print(f"  unavailable: {url} ({error})")
            continue
        if size != entry["size_bytes"]:
            problems.append(f"{url} is {size} bytes, the catalog says {entry['size_bytes']}")
            continue
        print(f"  ok: {url}")
        working = working or url
    if working is None:
        problems.append("no address serves the file")
    elif with_hash:
        found = sha256_of(working)
        if found != entry["sha256"][0]:
            problems.append(f"SHA-256 is {found}, the catalog says {entry['sha256'][0]}")
        else:
            print(f"  ok: SHA-256 {found}")
    return problems


def check_microsoft(entry: dict) -> list[str]:
    with open_url(entry["source"]["page"], {"User-Agent": BROWSER}) as response:
        page = response.read().decode("utf-8", errors="replace")
    listed = {value.lower() for value in re.findall(r"<td[^>]*>\s*([0-9A-F]{64})\s*</td>", page)}
    release = re.search(r"Version\s+(\w+)", page)
    print(f"  the page lists {len(listed)} hashes for version {release.group(1) if release else '?'}")
    if not listed:
        return ["the page lists no hashes; its layout may have changed"]
    problems = []
    if release and release.group(1) != entry["version"]:
        problems.append(f"the page is for version {release.group(1)}, the catalog for {entry['version']}")
    if listed != set(entry["sha256"]):
        problems.append("the hashes on the page are not the ones in the catalog")
    return problems


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--hash", nargs="*", default=[], metavar="ID")
    arguments = parser.parse_args()

    failed = False
    for entry in json.loads(CATALOG.read_text())["entries"]:
        print(f"{entry['id']} ({entry['name']} {entry['version']})")
        if entry["source"]["type"] == "direct":
            problems = check_direct(entry, entry["id"] in arguments.hash)
        else:
            problems = check_microsoft(entry)
        for problem in problems:
            print(f"  PROBLEM: {problem}")
        failed = failed or bool(problems)
    print("FAIL: the catalog needs updating" if failed else "PASS")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
