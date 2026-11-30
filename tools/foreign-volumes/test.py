#!/usr/bin/env python3
"""Tests the exFAT driver against volumes made by Windows or by macOS.

    test.py TOOL WORKDIR VARIANT

TOOL is the built `exfat_image` example, WORKDIR an empty folder for the
disk image, VARIANT one of the layouts below. Runs on the system whose
volumes are to be tested, which does everything a user's computer would:

1. It formats a disk image as exFAT and mounts it: Windows a VHD, macOS a
   disk image.
2. It fills the volume through its own driver: some thousands of files,
   long and non-ASCII names, files deleted again, files in pieces, and
   what the system adds without being asked.
3. The image is detached, mounted afresh and read again, so that every
   file is known as it is on the disk. Then it is detached for good and
   the driver examines it, as it does before
   every change. A refusal is a failure: the system's own volumes must
   pass.
4. The driver adds, replaces and deletes files, among them ones the system
   wrote, and examines the volume again.
5. The system mounts the volume again. Its checker must find nothing, and
   every file the driver did not touch must be there with the contents it
   had; the files the driver added must read back whole.
6. The system writes to the volume once more, and the driver examines the
   result.

Exits with status 1 and a line starting with FAILED when any of that does
not hold. With BOOTPILOT_EXPECT_SYSTEM_MADE=1 it also fails when the
system did not add its own folders and files to the volume (System Volume
Information on Windows; `._` files, .fseventsd and .Spotlight-V100 on
macOS), so that a test that has stopped covering them does not pass
unnoticed.
"""

import hashlib
import os
import pathlib
import platform
import random
import shutil
import subprocess
import sys
import time

WINDOWS = platform.system() == "Windows"

# Layouts: the size in MiB, the partition table and the cluster size (None
# for the system's choice).
VARIANTS = {
    "mbr": (1024, "mbr", None),
    "gpt-128k": (2048, "gpt", 128 * 1024),
    "bare-4k": (1024, "none", 4096),
}
if WINDOWS:
    # Windows does not put a file system on a disk without a table.
    del VARIANTS["bare-4k"]
    VARIANTS["mbr-4k"] = (1024, "mbr", 4096)

LABEL = "BPFOREIGN"
LETTER = "X"
# What the systems keep in a volume's top folder for themselves. Their
# contents change whenever the volume is mounted.
SYSTEM_FOLDERS = {
    "System Volume Information",
    "$RECYCLE.BIN",
    ".Spotlight-V100",
    ".fseventsd",
    ".Trashes",
    ".TemporaryItems",
}


class Failed(Exception):
    pass


def run(command, check=True, **options):
    """Runs a command, shows its output and returns it."""
    print("+", " ".join(str(part) for part in command), flush=True)
    done = subprocess.run(
        command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, **options
    )
    text = done.stdout.decode("utf-8", "replace")
    print(text, end="" if text.endswith("\n") else "\n", flush=True)
    if check and done.returncode != 0:
        raise Failed(f"{command[0]} ended with status {done.returncode}")
    return done.returncode, text


# --- Disk images, each system's way ---------------------------------------


class WindowsImage:
    """A fixed-size VHD: the disk's sectors followed by one of description."""

    def __init__(self, work, size_mib, table, cluster):
        self.path = work / "foreign.vhd"
        self.work = work
        self.size_mib, self.table, self.cluster = size_mib, table, cluster
        self.root = pathlib.Path(f"{LETTER}:\\")

    def diskpart(self, lines):
        script = self.work / "diskpart.txt"
        script.write_text("\n".join(lines) + "\n")
        run(["diskpart", "/s", str(script)])

    def create(self):
        unit = f" unit={self.cluster}" if self.cluster else ""
        self.diskpart(
            [
                f'create vdisk file="{self.path}" maximum={self.size_mib} type=fixed',
                "attach vdisk",
                f"convert {self.table}",
                "create partition primary",
                f"format fs=exfat quick label={LABEL}{unit}",
                f"assign letter={LETTER}",
            ]
        )

    def attach(self):
        self.diskpart([f'select vdisk file="{self.path}"', "attach vdisk"])
        # The volume usually comes back under its old letter. Ask for it
        # where it does not.
        for _ in range(20):
            if self.root.exists():
                return
            time.sleep(0.5)
        self.diskpart(
            [
                f'select vdisk file="{self.path}"',
                "select partition 1" if self.table == "mbr" else "select partition 2",
                f"assign letter={LETTER}",
            ]
        )
        if not self.root.exists():
            raise Failed("the volume did not come back after attaching")

    def detach(self):
        # diskpart itself has been seen to crash here on Windows Server
        # 2022. The volume is gone or it is not; that is what counts.
        for attempt in range(3):
            try:
                self.diskpart([f'select vdisk file="{self.path}"', "detach vdisk"])
            except Failed as failure:
                print(f"NOTE: {failure}", flush=True)
                time.sleep(3)
            if not self.root.exists():
                return
        raise Failed("the VHD could not be detached")

    def native_extras(self):
        """What only Windows does to a volume."""
        for name in ("hidden.txt", "system.txt", "readonly.txt"):
            (self.root / "attributes" / name).parent.mkdir(exist_ok=True)
            (self.root / "attributes" / name).write_text(name)
        run(["attrib", "+h", str(self.root / "attributes" / "hidden.txt")])
        run(["attrib", "+h", "+s", str(self.root / "attributes" / "system.txt")])
        run(["attrib", "+r", str(self.root / "attributes" / "readonly.txt")])
        # A file made long without being written: Windows records how far
        # it has been written apart from how long it is.
        run(["fsutil", "file", "createnew", str(self.root / "unwritten.bin"), "5000000"])
        # Windows makes this folder on its own, some time after a volume
        # appears.
        own = self.root / "System Volume Information"
        for _ in range(60):
            if own.exists():
                break
            time.sleep(0.5)
        return {"System Volume Information": own.exists()}

    def check_and_attach(self):
        """Attaches the image and has Windows examine the volume."""
        self.attach()
        status, text = run(["chkdsk", f"{LETTER}:"], check=False)
        if status != 0:
            raise Failed(f"chkdsk found fault with the volume (status {status})")
        _, text = run(["fsutil", "dirty", "query", f"{LETTER}:"])
        if "NOT" not in text.upper():
            raise Failed("Windows considers the volume dirty")


class MacImage:
    """A raw read-write disk image."""

    def __init__(self, work, size_mib, table, cluster):
        self.path = work / "foreign.dmg"
        self.root = work / "mounted"
        self.size_mib, self.table, self.cluster = size_mib, table, cluster
        self.device = None

    def create(self):
        layout = {"mbr": "MBRSPUD", "gpt": "GPTSPUD", "none": "NONE"}[self.table]
        command = ["hdiutil", "create", "-size", f"{self.size_mib}m", "-fs", "ExFAT"]
        command += ["-volname", LABEL, "-layout", layout]
        if self.cluster:
            command += ["-fsargs", f"-b {self.cluster}"]
        run(command + [str(self.path)])
        self.attach()

    def attach(self):
        self.root.mkdir(exist_ok=True)
        _, text = run(["hdiutil", "attach", "-mountpoint", str(self.root), str(self.path)])
        self.device = text.split()[0]

    def detach(self):
        for attempt in range(10):
            status, _ = run(["hdiutil", "detach", self.device], check=False)
            if status == 0:
                return
            time.sleep(2)
        run(["hdiutil", "detach", self.device, "-force"])

    def native_extras(self):
        """What only macOS does to a volume."""
        marked = self.root / "attributes"
        marked.mkdir(exist_ok=True)
        for name in ("tagged-a.txt", "tagged-b.txt", "tagged-c.txt"):
            (marked / name).write_text(name)
            # exFAT has no place for extended attributes: macOS keeps them
            # in a second file whose name starts with "._".
            run(["xattr", "-w", "com.example.bootpilot.note", "kept beside the file", str(marked / name)])
        run(["xattr", "-w", "com.example.bootpilot.note", "on a folder", str(marked)])
        (marked / "hidden.txt").write_text("hidden")
        run(["chflags", "hidden", str(marked / "hidden.txt")], check=False)
        # Spotlight's index. Whether it gets made depends on the machine's
        # indexing being on at all.
        run(["mdutil", "-i", "on", str(self.root)], check=False)
        run(["mdutil", "-E", str(self.root)], check=False)
        index = self.root / ".Spotlight-V100"
        for _ in range(40):
            if index.exists():
                break
            time.sleep(0.5)
        return {
            "._ files": any(name.startswith("._") for name in os.listdir(marked)),
            ".fseventsd": (self.root / ".fseventsd").exists(),
            ".Spotlight-V100": index.exists(),
        }

    def check_and_attach(self):
        """Has macOS examine the volume, then mounts it."""
        _, text = run(["hdiutil", "attach", "-nomount", str(self.path)])
        lines = [line.split() for line in text.splitlines() if line.strip()]
        # The volume is the disk itself, or the partition of a type that
        # exFAT volumes are given.
        volumes = [
            line[0]
            for line in lines
            if len(line) > 1 and ("NTFS" in line[1] or "Microsoft" in line[1])
        ]
        try:
            status, _ = run(["/sbin/fsck_exfat", "-n", (volumes or [lines[-1][0]])[0]], check=False)
        finally:
            run(["hdiutil", "detach", lines[0][0]], check=False)
        if status != 0:
            raise Failed(f"fsck_exfat found fault with the volume (status {status})")
        self.attach()


# --- What is written to the volume ------------------------------------------


def content(rng, size):
    return rng.randbytes(size)


def populate(root):
    """Fills the volume the way years of use would, in a minute."""
    rng = random.Random(20261130)

    # Some thousands of small files, a hundred to a folder; some empty.
    for folder in range(30):
        base = root / f"set{folder:02}"
        base.mkdir()
        for index in range(100):
            size = 0 if index % 25 == 7 else rng.randrange(1, 20000)
            (base / f"file-{index:03}.bin").write_bytes(content(rng, size))

    # One folder with so many files that it takes several clusters.
    many = root / "many"
    many.mkdir()
    for index in range(1500):
        (many / f"entry number {index:04} with a longer name.txt").write_bytes(
            content(rng, rng.randrange(1, 300))
        )

    # Folders inside folders.
    deep = root / "deep"
    for level in range(30):
        deep = deep / f"level{level:02}"
    deep.mkdir(parents=True)
    (deep / "leaf.txt").write_text("at the bottom")

    # Names: as long as exFAT allows, of lengths where one more character
    # takes another entry, and in scripts other than Latin.
    names = root / "names"
    names.mkdir()
    for length in (1, 14, 15, 16, 29, 30, 31, 45, 60, 100, 200, 255):
        (names / ("n" * length + ".txt")[-length:]).write_bytes(content(rng, 100))
    for name in (
        "தமிழ் கோப்பு.txt",
        "日本語のファイル.txt",
        "Ελληνικά ΑΒΓ αβγ ς.txt",
        "Кириллица.txt",
        "ÄÖÜ Straße ǅ ÿ.txt",
        "emoji 😀 and 𝄞 outside the first plane.txt",
        "with spaces  and.many.dots...txt",
        "UPPER and lower Case.TXT",
        "عربى.txt",
    ):
        (names / name).write_bytes(content(rng, 2000))
    other = root / "பூட்பைலட் フォルダ"
    other.mkdir()
    (other / "inside.txt").write_text("in a folder with a name that is not ASCII")

    # Files deleted again: single ones, and a whole tree.
    for folder in range(10):
        for index in range(0, 100, 3):
            (root / f"set{folder:02}" / f"file-{index:03}.bin").unlink()
    gone = root / "gone"
    for branch in range(4):
        (gone / f"branch{branch}").mkdir(parents=True)
        for index in range(50):
            (gone / f"branch{branch}" / f"leaf{index}.bin").write_bytes(content(rng, 5000))
    shutil.rmtree(gone)

    # Files in pieces: one written into the gaps that deleted files left,
    # and two that grew in turns.
    pieces = root / "pieces"
    pieces.mkdir()
    for index in range(40):
        (pieces / f"pad-{index:02}.bin").write_bytes(content(rng, 200_000))
    for index in range(0, 40, 2):
        (pieces / f"pad-{index:02}.bin").unlink()
    (pieces / "into the gaps.bin").write_bytes(content(rng, 6_000_000))
    for turn in range(20):
        for name in ("grown-a.bin", "grown-b.bin"):
            with open(pieces / name, "ab") as file:
                file.write(content(rng, 150_000))
                file.flush()
                os.fsync(file.fileno())

    # A file with a hole, and one cut short after being written.
    with open(root / "hole.bin", "wb") as file:
        file.seek(3_000_000)
        file.write(b"end")
    with open(root / "cut.bin", "wb") as file:
        file.write(content(rng, 900_000))
        file.truncate(123_456)

    # Renamed files and folders: the entries move, the data stays.
    (root / "set20" / "file-001.bin").rename(root / "set20" / "renamed to something much longer.bin")
    (root / "set21").rename(root / "set21 renamed")
    (root / "set22" / "file-002.bin").rename(root / "names" / "moved here.bin")

    # What a user who manages images with the computer leaves: the images
    # folder with images in it, and Ventoy's settings.
    images = root / "BootPilot"
    images.mkdir()
    (images / "native.iso").write_bytes(content(rng, 3_000_000))
    (images / "native-kept.iso").write_bytes(content(rng, 1_500_000))
    settings = root / "ventoy"
    settings.mkdir()
    (settings / "ventoy.json").write_text('{ "control": [ { "VTOY_MENU_TIMEOUT": "10" } ] }\n')


def manifest(root):
    """Every file and folder on the volume with its size and SHA-256."""
    found = {}
    for folder, folders, files in os.walk(root):
        relative = pathlib.Path(folder).relative_to(root)
        if relative == pathlib.Path("."):
            folders[:] = [name for name in folders if name not in SYSTEM_FOLDERS]
        for name in folders:
            found[(relative / name).as_posix()] = "folder"
        for name in files:
            digest = hashlib.sha256((pathlib.Path(folder) / name).read_bytes()).hexdigest()
            found[(relative / name).as_posix()] = digest
    return found


def compare(before, after, removed, added):
    """Checks that `after` is `before` with exactly the stated changes."""
    expected = dict(before)
    for path in removed:
        if expected.pop(path, None) is None:
            raise Failed(f"{path} was not on the volume to begin with")
    expected.update(added)
    problems = []
    for path in sorted(set(expected) | set(after)):
        if path not in after:
            problems.append(f"missing: {path}")
        elif path not in expected:
            problems.append(f"unexpected: {path}")
        elif expected[path] != after[path]:
            problems.append(f"changed: {path}")
    for problem in problems[:40]:
        print(problem)
    if problems:
        raise Failed(f"{len(problems)} files are not as they should be")


def differences(kept, now):
    """Says where a file differs from the copy kept of it, if it does."""
    if not now.exists():
        return
    old, new = kept.read_bytes(), now.read_bytes()
    if old == new:
        return
    block = 4096
    blocks = [
        index
        for index in range(max(len(old), len(new)) // block + 1)
        if old[index * block : (index + 1) * block] != new[index * block : (index + 1) * block]
    ]
    zeros = sum(1 for index in blocks if not any(new[index * block : (index + 1) * block]))
    print(
        f"DIFFERS {now.name}: {len(old)} bytes before, {len(new)} now; {len(blocks)} blocks of "
        f"{block} differ, the first at {blocks[0] * block}, the last at {blocks[-1] * block}; "
        f"{zeros} of them are now all zeros",
        flush=True,
    )


def sha256(path):
    return hashlib.sha256(pathlib.Path(path).read_bytes()).hexdigest()


def main():
    tool, work, variant = sys.argv[1], pathlib.Path(sys.argv[2]).resolve(), sys.argv[3]
    if variant not in VARIANTS:
        raise Failed(f"no variant {variant} on this system; there are {sorted(VARIANTS)}")
    work.mkdir(parents=True, exist_ok=True)
    image = (WindowsImage if WINDOWS else MacImage)(work, *VARIANTS[variant])

    def driver(*arguments):
        status, text = run([tool, arguments[0], str(image.path), *arguments[1:]], check=False)
        if status != 0:
            raise Failed(f"the driver's `{arguments[0]}` did not succeed: {text.strip()}")
        return text

    print(f"== {platform.platform()}: making and filling a volume ({variant})", flush=True)
    image.create()
    populate(image.root)
    extras = image.native_extras()
    for what, present in extras.items():
        print(f"SYSTEM-MADE {what}: {'present' if present else 'ABSENT'}", flush=True)
    if os.environ.get("BOOTPILOT_EXPECT_SYSTEM_MADE") == "1" and not all(extras.values()):
        raise Failed("the system did not put on the volume what it was expected to")
    cached = manifest(image.root)
    print(f"{len(cached)} files and folders on the volume", flush=True)
    image.detach()

    # What counts is what the system put on the disk, not what it holds in
    # memory while the volume is mounted. So the volume is mounted afresh
    # and read again before the driver has touched it. A file that reads
    # differently now was changed by the system alone; that is noted, and
    # the file is held to what is on the disk.
    print("== the system reads back what it wrote", flush=True)
    image.attach()
    before = manifest(image.root)
    unstable = sorted(
        path for path in set(cached) | set(before) if cached.get(path) != before.get(path)
    )
    for path in unstable:
        print(f"SYSTEM-CHANGED {path}: differs after a remount, before the driver ran", flush=True)
    kept = work / "kept"
    shutil.copytree(image.root / "pieces", kept / "pieces")
    image.detach()

    print("== the driver examines the volume as the system left it", flush=True)
    driver("check")

    print("== the driver changes the volume", flush=True)
    rng = random.Random(7)
    sources = {}
    for name, size in (("one.iso", 7_000_000), ("two.iso", 333_333), ("three.img", 70_000_000)):
        sources[name] = work / name
        sources[name].write_bytes(rng.randbytes(size))
    new_settings = work / "ventoy.json"
    new_settings.write_text(
        '{ "control": [ { "VTOY_MENU_TIMEOUT": "10" }, '
        '{ "VTOY_DEFAULT_SEARCH_ROOT": "/BootPilot" } ] }\n'
    )
    driver("add", "BootPilot", "added one.iso", str(sources["one.iso"]))
    driver("add", "BootPilot", "added two.iso", str(sources["two.iso"]))
    driver("delete", "BootPilot", "native.iso")
    driver("add", "BootPilot", "added three.img", str(sources["three.img"]))
    driver("delete", "BootPilot", "added one.iso")
    driver("put", "ventoy", "ventoy.json", str(new_settings))
    driver("add", "A new folder", "in a new folder.iso", str(sources["two.iso"]))
    # Into folders the system filled: one with deleted entries to reuse,
    # one that is full to its last cluster or near it.
    driver("add", "set00", "added among deleted.iso", str(sources["two.iso"]))
    driver("add", "many", "added to a large folder with a long name.iso", str(sources["two.iso"]))
    driver("delete", "pieces", "into the gaps.bin")
    driver("delete", "pieces", "grown-a.bin")
    driver("check")

    print("== the system reads the volume the driver changed", flush=True)
    image.check_and_attach()
    after = manifest(image.root)
    two = sha256(sources["two.iso"])
    for name in sorted(os.listdir(kept / "pieces")):
        differences(kept / "pieces" / name, image.root / "pieces" / name)
    compare(
        before,
        after,
        removed=["BootPilot/native.iso", "pieces/into the gaps.bin", "pieces/grown-a.bin"],
        added={
            "BootPilot/added two.iso": two,
            "BootPilot/added three.img": sha256(sources["three.img"]),
            "ventoy/ventoy.json": sha256(new_settings),
            "A new folder": "folder",
            "A new folder/in a new folder.iso": two,
            "set00/added among deleted.iso": two,
            "many/added to a large folder with a long name.iso": two,
        },
    )
    print(f"all {len(after)} files and folders are as they should be", flush=True)

    print("== the system writes to the volume the driver changed", flush=True)
    rng = random.Random(8)
    (image.root / "BootPilot" / "added two.iso").unlink()
    (image.root / "BootPilot" / "written afterwards.iso").write_bytes(rng.randbytes(4_000_000))
    (image.root / "A new folder" / "beside it.txt").write_text("written by the system")
    shutil.rmtree(image.root / "set05")
    final = manifest(image.root)
    image.detach()
    driver("check")
    driver("delete", "BootPilot", "written afterwards.iso")
    driver("check")
    image.check_and_attach()
    del final["BootPilot/written afterwards.iso"]
    compare(final, manifest(image.root), removed=[], added={})
    image.detach()
    print(f"PASSED ({variant})", flush=True)


if __name__ == "__main__":
    try:
        main()
    except Failed as failure:
        print(f"FAILED: {failure}", flush=True)
        sys.exit(1)
