#!/usr/bin/env python3
"""Flashes an image to the VM's virtual USB drive through BootPilot's real UI.

    flash_test.py IMAGE.iso

The script plays the user: it picks the image in the system file picker,
chooses the drive, grants USB access, types the confirmation digits and
waits for the result. It then checks that the SHA-256 the app reports after
its read-back equals the SHA-256 of the image on the host.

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


def choose_image() -> None:
    tap_when_shown(r"Image: not chosen", "the image token")
    tap_when_shown(r"Choose a file", "the image sheet")

    # The system file picker. It may open on Recent, where a file that was
    # just pushed is not listed, so fall back to the Downloads root.
    file_pattern = re.escape(GUEST_IMAGE_NAME)
    try:
        entry = wait_for(file_pattern, "the image in the file picker", timeout=15)
    except TestFailure:
        tap_when_shown(r"Show roots", "the file picker's menu")
        tap_when_shown(r"^Downloads?\b", "the Downloads root")
        entry = wait_for(file_pattern, "the image in Downloads", timeout=30)
    snapshot("file_picker")
    tap(entry)
    wait_for(rf"Image: {file_pattern}", "the chosen image in the sentence")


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
    image = Path(sys.argv[1])
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    expected_capacity = os.environ.get("VM_USB_BYTES")
    expected_sha256 = hashlib.sha256(image.read_bytes()).hexdigest()
    print(f"Image: {image} ({image.stat().st_size} bytes), sha256 {expected_sha256}")

    adb("push", str(image), f"/sdcard/Download/{GUEST_IMAGE_NAME}", timeout=600)
    # Make the file visible to the system file picker.
    adb(
        "shell", "am", "broadcast", "-a", "android.intent.action.MEDIA_SCANNER_SCAN_FILE",
        "-d", f"file:///sdcard/Download/{GUEST_IMAGE_NAME}", check=False,
    )
    # The notification prompt would otherwise appear over the confirm screen.
    adb("shell", "pm", "grant", PACKAGE, "android.permission.POST_NOTIFICATIONS")
    adb("logcat", "-c", check=False)
    adb("shell", "am", "start", "-n", f"{PACKAGE}/.MainActivity")

    try:
        wait_for(r"Image: not chosen", "the home screen", timeout=90)
        snapshot("home")
        choose_image()
        choose_drive()
        confirm_wipe(int(expected_capacity) if expected_capacity else None)
        result = wait_for_result(timeout=900)

        if "The drive is ready" not in result:
            raise TestFailure(f"The flash did not succeed:\n{result}")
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
