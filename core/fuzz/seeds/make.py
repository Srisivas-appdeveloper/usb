#!/usr/bin/env python3
"""Writes the seed inputs of the fuzz targets, next to this file.

A seed is an input that already does something sensible: it damages one
known field of the drive with a harmless value and then lists, adds and
deletes files. From there the fuzzer only has to change the value to reach
the code that deals with a bad one. Without seeds it has to discover the
whole shape of such an input by chance, which a short run does not manage.

The byte layout is the one `src/lib.rs` and the targets read. Run this
again after changing either: python3 seeds/make.py
"""

import pathlib
import struct

HERE = pathlib.Path(__file__).parent


def write(target: str, name: str, data: bytes) -> None:
    folder = HERE / target
    folder.mkdir(exist_ok=True)
    (folder / name).write_bytes(data)


def u32(value: int) -> bytes:
    return struct.pack("<I", value)


def u64(value: int) -> bytes:
    return struct.pack("<Q", value)


# --- Damage to the exFAT volume (shared by two targets) -------------------

REPAIR_ALL = bytes([7])
damages = {"none": bytes([0])}
# Kind 4: a field of the boot sector, by its index in BOOT_FIELDS.
for index in range(11):
    damages[f"boot{index}"] = bytes([1, 4, index]) + u64(4096)
# Kind 5: a field of a folder entry. Entries 0 to 2 are the label, the
# bitmap and the up-case table; each file after that takes three.
for entry in (1, 2, 3, 4, 6, 7, 9, 10, 12):
    for field in range(7):
        damages[f"entry{entry}_{field}"] = bytes([1, 5, entry, field]) + u64(5)
# Kind 6: a link of the FAT, to a cluster nearby and to anywhere.
for cluster in (2, 5, 12, 40):
    damages[f"fat{cluster}_near"] = bytes([1, 6, cluster, 0, cluster])
    damages[f"fat{cluster}_far"] = bytes([1, 6, cluster, 1]) + u32(0xFFFFFFF7)
# Kind 7: a byte of the allocation bitmap.
for byte in (0, 1, 3):
    damages[f"bitmap{byte}"] = bytes([1, 7, byte, 0x55])
# Two at once: a file's first cluster and its length.
damages["entry4_both"] = bytes([2, 5, 4, 4]) + u64(4) + bytes([5, 4, 6]) + u64(40000)

SIZE = bytes([0]) + u32(20000)  # a size that fits
NEW, A, C, D = 3, 0, 1, 2  # names, as `name()` numbers them

# The entries of the two folders, which come after those of the files.
for entry in range(13, 22):
    for field in (3, 4, 5, 6):
        damages[f"entry{entry}_{field}"] = bytes([1, 5, entry, field]) + u64(5)

F, IMAGES, SETTINGS_FOLDER, SETTINGS = 6, 7, 8, 9  # more names
IN_IMAGES, IN_SETTINGS, IN_TOP = bytes([0]), bytes([1]), bytes([2])  # `folder()`

# exfat_volume: list, delete a.iso, add new.iso, delete d.iso, free space,
# reopen, add new.iso again, list.
exfat_ops = (
    bytes([0, 2, A, 1, NEW]) + SIZE + bytes([2, D, 4, 5, 1, NEW]) + SIZE + bytes([0])
)
for name, damage in damages.items():
    write("exfat_volume", name, REPAIR_ALL + damage + exfat_ops)
# The same volume used through its folders: list the images folder, read
# and rewrite the settings, add an image to the folder, move a.iso into
# it, delete the image that was there, make a folder.
folder_ops = (
    bytes([6]) + IN_IMAGES
    + bytes([10]) + IN_SETTINGS + bytes([SETTINGS])
    + bytes([11]) + IN_SETTINGS + bytes([SETTINGS, 3])
    + bytes([7]) + IN_IMAGES + bytes([NEW]) + SIZE
    + bytes([12, A]) + IN_IMAGES
    + bytes([8]) + IN_IMAGES + bytes([F])
    + bytes([9, NEW])
)
for name, damage in damages.items():
    write("exfat_volume", f"folders_{name}", REPAIR_ALL + damage + folder_ops)

# ventoy_drive: the same damage, then damage outside the volume, then
# read the library, delete c.iso, add new.iso, list, delete d.iso.
# Then the images folder: delete the image in it, move the others in.
ventoy_ops = bytes([0, 2, C, 1, NEW]) + SIZE + bytes([3, 2, D, 0, 2, F, 4, 3])
for name, damage in damages.items():
    write("ventoy_drive", name, REPAIR_ALL + damage + bytes([0]) + ventoy_ops)
# Damage to the partition table: each number of its first two entries
# (sector 0, offset 446 on), the GPT header's place, the EFI label.
for offset in (446, 450, 454, 458, 462, 466, 470, 474, 510):
    outside = bytes([1, 0, offset & 0xFF, offset >> 8, 3]) + u32(2048)
    write("ventoy_drive", f"table{offset}", REPAIR_ALL + bytes([0]) + outside + ventoy_ops)
write(
    "ventoy_drive",
    "efi_label",
    REPAIR_ALL + bytes([0, 1, 4, 43, 0, 6]) + b"VTOYEFJ" + ventoy_ops,
)
write(
    "ventoy_drive",
    "gpt_marker",
    REPAIR_ALL + bytes([0, 1, 0, 450 & 0xFF, 1, 0, 0xEE]) + ventoy_ops,
)

# --- partition_table: whole first sectors ---------------------------------

BLOCKS = 200_000
EFI = 65_536
EFI_START = BLOCKS - EFI


def mbr(entries) -> bytes:
    sector = bytearray(512)
    for index, (kind, start, sectors) in enumerate(entries):
        at = 446 + 16 * index
        sector[at + 4] = kind
        sector[at + 8 : at + 16] = u32(start) + u32(sectors)
    sector[510:] = b"\x55\xaa"
    return bytes(sector)


def label_sector() -> bytes:
    sector = bytearray(512)
    sector[43:50] = b"VTOYEFI"
    return bytes(sector)


def drive(sectors, elsewhere: int, there: bytes) -> bytes:
    # Byte 0 chooses the size: 1 is a drive of 200,000 sectors.
    head = bytes([1]) + b"".join(sectors)
    return head + u64(elsewhere) + there


empty = bytes(512)
ventoy_mbr = mbr([(0x07, 2048, EFI_START - 2048), (0xEF, EFI_START, EFI)])
write(
    "partition_table",
    "ventoy_mbr",
    drive([ventoy_mbr] + [empty] * 5, EFI_START, label_sector()),
)

header = bytearray(512)
header[:8] = b"EFI PART"
header[72:80] = u64(2)
header[80:84] = u32(128)
header[84:88] = u32(128)
entries = bytearray(512)
for index, (first, last) in enumerate([(2048, EFI_START - 1), (EFI_START, BLOCKS - 1)]):
    at = 128 * index
    entries[at : at + 16] = bytes(range(1, 17))
    entries[at + 32 : at + 48] = u64(first) + u64(last)
protective = mbr([(0xEE, 1, BLOCKS - 1)])
write(
    "partition_table",
    "ventoy_gpt",
    drive(
        [protective, bytes(header), bytes(entries)] + [empty] * 3,
        EFI_START,
        label_sector(),
    ),
)
write("partition_table", "blank", drive([empty] * 6, 0, empty))
write(
    "partition_table",
    "one_partition",
    drive([mbr([(0x0C, 2048, BLOCKS - 2048)])] + [empty] * 5, 2048, empty),
)

# --- plan and text ---------------------------------------------------------

# --- usb_device: what the device answers, call by call ----------------------

inquiry = bytearray(36)
inquiry[1] = 0x80  # removable
inquiry[4] = 31
inquiry[8:16] = b"SanDisk "
inquiry[16:32] = b"Ultra           "
SENT = bytes([0x10])  # the command went out
DATA = bytes([0x1A])  # as much data as was asked for follows
PASSED = bytes([0x14]) + u32(0) + bytes([0])  # a status block: no residue, passed
FAILED = bytes([0x14]) + u32(0) + bytes([1])

honest = SENT + DATA + bytes(inquiry) + PASSED  # INQUIRY
honest += SENT + PASSED  # TEST UNIT READY
honest += SENT + DATA + struct.pack(">II", 60_062_499, 512) + PASSED  # READ CAPACITY
honest += SENT + DATA + bytes(512) + PASSED  # one block
honest += SENT + DATA + bytes(1536) + PASSED  # three blocks
write("usb_device", "honest", honest)

sense = bytearray(18)
sense[0] = 0x70
sense[2] = 0x02  # not ready
sense[7] = 10
sense[12] = 0x3A  # medium not present
no_medium = SENT + DATA + bytes(inquiry) + PASSED
no_medium += SENT + FAILED + SENT + DATA + bytes(sense) + PASSED
write("usb_device", "no_medium", no_medium)

for index, plan in enumerate(
    [
        '{"image":"ubuntu-desktop","mode":"raw"}',
        '{"image":"windows-11","mode":"multiboot"}',
        '{"image":"own_file","mode":"multiboot"}',
        '{"image":"own_file","mode":"raw","target_device":"/dev/sda"}',
        '{"image":"netboot-xyz","mode":"raw","confirm":true}',
    ]
):
    # Byte 0 says what is known: a file with a size, a drive, its layout.
    for shape in (0, 0x07, 0x17):
        context = {
            0: b"",
            0x07: u64(7_000_000_000) + u64(8_000_000_000),
            0x17: u64(2_000_000_000) + u64(32_000_000_000) + u32(2) + u64(3_000_000_000),
        }[shape]
        write("plan", f"plan{index}_{shape:02x}", bytes([shape]) + context + plan.encode())
    # A multiboot drive with one image in its folder and three outside it.
    older = u64(2_000_000_000) + u64(32_000_000_000) + u32(3 << 16 | 1) + u64(3_000_000_000)
    write("plan", f"plan{index}_older", bytes([0x17]) + older + plan.encode())

for index, text in enumerate(
    [
        "https://software.download.prss.microsoft.com/dbazure/Win11_26H2_English_x64.iso?t=a&P1=1",
        "https://software-download.microsoft.com/pr/Win11.iso",
        "https://user@software.download.prss.microsoft.com:8443/a/..%2f.iso#x",
        "lenvo thinkpd t14s",
        "ubuntu-26.04.1-desktop-amd64.iso",
        '{"schema":1,"checked":"2026-01-01","entries":[]}',
        # Settings files as found on a Ventoy drive.
        '{ "control": [ { "VTOY_MENU_TIMEOUT": "10" }, { "VTOY_DEFAULT_SEARCH_ROOT": "/ISO" } ] }',
        '{"control":[{"VTOY_DEFAULT_SEARCH_ROOT":"/BootPilot"}]}',
        '{ "theme": { "file": "/ventoy/theme.txt", "gfxmode": "1920x1080" },\n'
        '  "control_uefi": [ { "VTOY_DEFAULT_SEARCH_ROOT": "/A" } ],\n'
        '  "menu_alias": [ { "image": "/a b.iso", "alias": "x \\" y" } ], "n": [1, 2.5, true, null] }',
        '{ "control": { "VTOY_DEFAULT_SEARCH_ROOT": "/ISO" }, "control": [] }',
        "\ufeff{}",
    ]
):
    write("text_inputs", f"text{index}", text.encode())
