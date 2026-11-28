#!/usr/bin/env python3
"""Puts an image on the VM's virtual USB drive through BootPilot's real UI.

    flash_test.py IMAGE.iso                    raw flash of a local file
    flash_test.py IMAGE.iso --multiboot        set up a multiboot drive
    flash_test.py IMAGE --catalog "TITLE"      download from the catalog,
                                               then raw flash

The script plays the user: it picks the image in the system file picker,
chooses the drive, grants USB access, types the confirmation digits and
waits for the result. With --multiboot it first changes the kind of drive
to "a multiboot drive" and has the app download the Ventoy release it
needs. With --catalog the image is not pushed to the guest: the app
downloads the catalog entry called TITLE itself, over the guest's network,
and IMAGE is the host's own copy of that file to compare against. It then
checks that the SHA-256 the app reports after its read-back equals the
SHA-256 of the image on the host.

It drives the guest with adb only: `uiautomator dump` to see the screen and
`input` to act on it. Every step leaves a screenshot and the screen's node
tree in OUT_DIR, which is what to look at when a run fails.

Environment:
    ADB_HOST      adb address of the guest (default localhost:5556)
    OUT_DIR       where to put screenshots, node trees and logcat
    VM_USB_BYTES  size of the virtual drive; the capacity the app shows on
                  the confirm screen must equal it
"""

from __future__ import annotations

import argparse
import hashlib
import os
import re
import subprocess
import sys
import time
import xml.etree.ElementTree as ET
from pathlib import Path

PACKAGE = "org.bootpilot.app"
GUEST_IMAGE_NAME = "bootpilot-test.iso"
ADB = ["adb", "-s", os.environ.get("ADB_HOST", "localhost:5556")]
OUT_DIR = Path(os.environ.get("OUT_DIR", "vm-outputs"))

_step = 0


class TestFailure(Exception):
    pass


def adb(*args: str, timeout: int = 120, check: bool = True) -> str:
    result = subprocess.run(
        [*ADB, *args], capture_output=True, timeout=timeout, check=False
    )
    output = result.stdout.decode(errors="replace")
    if check and result.returncode != 0:
        raise TestFailure(
            f"adb {' '.join(args)} failed: {result.stderr.decode(errors='replace')}"
        )
    return output


def dump() -> ET.Element | None:
    """Returns the screen's node tree, or None if it could not be read.

    uiautomator refuses to dump while the screen keeps changing (a spinner,
    a progress display), so callers poll.
    """
    adb("shell", "uiautomator", "dump", "/sdcard/window.xml", check=False)
    xml = adb("exec-out", "cat", "/sdcard/window.xml", check=False)
    adb("shell", "rm", "-f", "/sdcard/window.xml", check=False)
    try:
        return ET.fromstring(xml)
    except ET.ParseError:
        return None


def label(node: ET.Element) -> str:
    """What a node says: its text and its accessibility description."""
    return f"{node.get('text', '')}\n{node.get('content-desc', '')}"


def find(root: ET.Element | None, pattern: str) -> ET.Element | None:
    if root is None:
        return None
    regex = re.compile(pattern)
    for node in root.iter("node"):
        if regex.search(label(node)):
            return node
    return None


def snapshot(name: str) -> None:
    """Saves a screenshot and the node tree as evidence of a step."""
    global _step
    _step += 1
    stem = OUT_DIR / f"{_step:02d}_{name}"
    png = subprocess.run(
        [*ADB, "exec-out", "screencap", "-p"], capture_output=True, check=False
    ).stdout
    stem.with_suffix(".png").write_bytes(png)
    root = dump()
    if root is not None:
        ET.ElementTree(root).write(stem.with_suffix(".xml"), encoding="unicode")


def wait_for(pattern: str, what: str, timeout: int = 60) -> ET.Element:
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        node = find(dump(), pattern)
        if node is not None:
            return node
        time.sleep(1)
    snapshot(f"timeout_{re.sub(r'[^a-z0-9]+', '_', what.lower())}")
    raise TestFailure(f"Timed out after {timeout}s waiting for {what}")


def tap(node: ET.Element) -> None:
    left, top, right, bottom = map(int, re.findall(r"\d+", node.get("bounds", "")))
    adb("shell", "input", "tap", str((left + right) // 2), str((top + bottom) // 2))


def tap_when_shown(pattern: str, what: str, timeout: int = 60) -> None:
    tap(wait_for(pattern, what, timeout))


def screen_height() -> int:
    size = re.search(r"(\d+)x(\d+)", adb("shell", "wm", "size"))
    if size is None:
        raise TestFailure("The guest did not report its screen size")
    return int(size.group(2))


def tap_scrolling(pattern: str, what: str, attempts: int = 20) -> None:
    """Taps a node that may be further down the page, scrolling to it."""
    height = screen_height()
    for _ in range(attempts):
        node = find(dump(), pattern)
        if node is not None:
            _, top, _, bottom = map(int, re.findall(r"\d+", node.get("bounds", "")))
            if height * 0.12 < (top + bottom) / 2 < height * 0.88:
                tap(node)
                return
        adb(
            "shell", "input", "swipe",
            "300", str(int(height * 0.7)), "300", str(int(height * 0.4)), "300",
        )
        time.sleep(1)
    snapshot(f"not_found_{re.sub(r'[^a-z0-9]+', '_', what.lower())}")
    raise TestFailure(f"Could not scroll to {what}")


def push_to_downloads(local: Path, name: str) -> None:
    """Copies a file into the guest and makes the file picker see it."""
    adb("push", str(local), f"/sdcard/Download/{name}", timeout=600)
    adb(
        "shell", "am", "broadcast", "-a", "android.intent.action.MEDIA_SCANNER_SCAN_FILE",
        "-d", f"file:///sdcard/Download/{name}", check=False,
    )


def pick_in_file_picker(name: str) -> None:
    """Chooses a file in the system file picker, which is already open.

    The picker may open on Recent, where a file that was just pushed is not
    listed, so fall back to the Downloads root.
    """
    file_pattern = re.escape(name)
    try:
        entry = wait_for(file_pattern, f"{name} in the file picker", timeout=15)
    except TestFailure:
        tap_when_shown(r"Show roots", "the file picker's menu")
        tap_when_shown(r"^Downloads?\b", "the Downloads root")
        entry = wait_for(file_pattern, f"{name} in Downloads", timeout=30)
    snapshot("file_picker")
    tap(entry)


def choose_image() -> None:
    tap_when_shown(r"Image: not chosen", "the image token")
    tap_when_shown(r"Choose a file", "the image sheet")
    pick_in_file_picker(GUEST_IMAGE_NAME)
    wait_for(rf"Image: {re.escape(GUEST_IMAGE_NAME)}", "the chosen image in the sentence")


def choose_multiboot() -> None:
    tap_when_shown(r"Kind of drive: a single bootable drive", "the kind-of-drive token")
    tap_when_shown(r"A multiboot drive", "the multiboot choice")
    wait_for(r"Kind of drive: a multiboot drive", "the multiboot sentence")


def download_ventoy() -> None:
    """Has the app fetch the Ventoy release over the guest's network."""
    tap_scrolling(r"Download Ventoy [\d.]+", "the Ventoy download button")
    wait_for(
        r"Downloaded and verified\. It is on this phone",
        "the Ventoy download to finish",
        timeout=600,
    )
    snapshot("ventoy_downloaded")


def download_from_catalog(title: str) -> str:
    """Downloads a catalog entry in the app, makes it the plan's image and
    returns the file name the app shows for it."""
    tap_when_shown(r"Image: not chosen", "the image token")
    tap_when_shown(r"Download an image", "the image sheet")
    wait_for(r"Catalog", "the catalog")
    snapshot("catalog")
    tap_scrolling(rf"^\n?Download {re.escape(title)}$", f"the download button of {title}")
    # The entry's own button turns into "Use" once the file is verified.
    # The notice at the top of the page says so too, but it is scrolled
    # out of view by now.
    wait_for(rf"^\n?Use {re.escape(title)}$", "the download to finish", timeout=600)
    snapshot("downloaded")
    tap_scrolling(rf"^\n?Use {re.escape(title)}$", f"the use button of {title}")
    chosen = wait_for(r"Image: (?!not chosen)", "the downloaded image in the sentence")
    return re.search(r"Image: (\S+)", label(chosen)).group(1)


def choose_drive() -> None:
    tap_when_shown(r"USB drive: not chosen", "the drive token")
    tap_when_shown(r"USB ID [0-9a-f]{4}:[0-9a-f]{4}", "a drive in the drive sheet")

    # Android asks whether BootPilot may use the USB device.
    tap_when_shown(r"^(OK|Allow)\n", "Android's USB permission dialog")

    verdict = wait_for(
        r"USB drive: .*(can be written|cannot be used|could not be read)",
        "the core's verdict on the drive",
        timeout=90,
    )
    snapshot("drive_checked")
    if "can be written" not in label(verdict):
        raise TestFailure(f"The drive was not accepted: {label(verdict).strip()}")


def confirm_wipe(expected_capacity: int | None) -> None:
    tap_when_shown(r"^\n?Continue$", "the Continue button")
    wait_for(r"Everything on this drive will be erased", "the confirm-wipe screen")
    snapshot("confirm_wipe")

    capacity_node = wait_for(r"[\d,]+ bytes", "the exact capacity")
    capacity = int(
        re.search(r"([\d,]+) bytes", label(capacity_node)).group(1).replace(",", "")
    )
    print(f"Capacity shown by the app: {capacity} bytes")
    if expected_capacity is not None and capacity != expected_capacity:
        raise TestFailure(
            f"The app reports {capacity} bytes but the virtual drive is "
            f"{expected_capacity} bytes"
        )

    root = dump()
    field = next(
        (n for n in root.iter("node") if n.get("class") == "android.widget.EditText"),
        None,
    )
    if field is None:
        raise TestFailure("No digit field on the confirm-wipe screen")
    tap(field)
    time.sleep(1)
    adb("shell", "input", "text", f"{capacity % 10000:04d}")
    time.sleep(1)
    snapshot("digits_typed")
    tap_when_shown(r"Erase drive and flash", "the erase button")


def wait_for_result(timeout: int) -> str:
    """Waits for the job to end and returns what the result screen says."""
    endings = r"The drive is ready|The drive was not finished|Flashing was cancelled"
    wait_for(endings, "the flash to finish", timeout=timeout)
    time.sleep(2)
    snapshot("result")
    root = dump()
    if root is None:
        raise TestFailure("The result screen could not be read")
    return "\n".join(label(node) for node in root.iter("node"))


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("image", type=Path)
    parser.add_argument("--multiboot", action="store_true", help="set up a multiboot drive")
    parser.add_argument("--catalog", metavar="TITLE", help="download this catalog entry in the app")
    arguments = parser.parse_args()

    image = arguments.image
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    expected_capacity = os.environ.get("VM_USB_BYTES")
    expected_sha256 = hashlib.sha256(image.read_bytes()).hexdigest()
    print(f"Image: {image} ({image.stat().st_size} bytes), sha256 {expected_sha256}")

    if not arguments.catalog:
        push_to_downloads(image, GUEST_IMAGE_NAME)
    # The notification prompt would otherwise appear over the confirm screen.
    adb("shell", "pm", "grant", PACKAGE, "android.permission.POST_NOTIFICATIONS")
    adb("logcat", "-c", check=False)
    adb("shell", "am", "start", "-n", f"{PACKAGE}/.MainActivity")

    try:
        wait_for(r"Image: not chosen", "the home screen", timeout=90)
        snapshot("home")
        if arguments.multiboot:
            choose_multiboot()
        if arguments.catalog:
            print(f"Downloaded in the app: {download_from_catalog(arguments.catalog)}")
        else:
            choose_image()
        choose_drive()
        if arguments.multiboot:
            download_ventoy()
        confirm_wipe(int(expected_capacity) if expected_capacity else None)
        result = wait_for_result(timeout=900)

        if "The drive is ready" not in result:
            raise TestFailure(f"The job did not succeed:\n{result}")
        reported = re.search(r"SHA-256: ([0-9a-f]{64})", result)
        if reported is None:
            raise TestFailure(f"No SHA-256 on the result screen:\n{result}")
        print(f"SHA-256 reported by the app after read-back: {reported.group(1)}")
        if reported.group(1) != expected_sha256:
            raise TestFailure(
                f"SHA-256 mismatch: the image is {expected_sha256}, "
                f"the app read back {reported.group(1)}"
            )
        print("PASS: the app's read-back SHA-256 equals the image's SHA-256")
        return 0
    except TestFailure as failure:
        print(f"FAIL: {failure}", file=sys.stderr)
        snapshot("failure")
        return 1
    finally:
        (OUT_DIR / "logcat.txt").write_text(adb("logcat", "-d", check=False))


if __name__ == "__main__":
    sys.exit(main())
