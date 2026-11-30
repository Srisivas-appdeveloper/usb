#!/usr/bin/env bash
# Checks a Ventoy stick image from the outside, with nothing of BootPilot
# involved:
#
#   1. the data partition passes the system's exFAT checker;
#   2. the kernel's exFAT driver reads the image file back unchanged, from
#      the images folder;
#   3. Ventoy's settings on the stick limit its boot menu to that folder;
#   4. the stick boots in a virtual PC, in BIOS and in UEFI mode, far enough
#      that Ventoy starts the image and the image prints its marker.
#
#     tools/virtual-usb/check-ventoy-stick.sh STICK.img IMAGE.iso NAME_ON_STICK OUT_DIR MARKER [OTHER_MARKER]
#
# NAME_ON_STICK is the image's file name in the stick's BootPilot folder.
# OTHER_MARKER is printed by an image that is on the stick but outside that
# folder, and so must not start.
#
# Needs: exfatprogs, qemu-system-x86, ovmf, socat, and sudo for mounting.
set -euo pipefail

stick="${1:?stick image}"
image="${2:?the image that was copied onto it}"
name="${3:?file name of the image on the stick}"
out="${4:?output directory}"
marker="${5:?marker the image prints when it boots}"
other="${6:-}"
folder=BootPilot
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
mkdir -p "$out"

# The first partition table entry: start sector and sector count, which sit
# at bytes 454 and 458 of the first sector.
layout="$(python3 -c '
import struct, sys
sector = open(sys.argv[1], "rb").read(512)
if sector[510:512] != bytes([0x55, 0xAA]):
    sys.exit("the stick has no partition table")
print(*struct.unpack_from("<II", sector, 454))
' "$stick")"
read -r start sectors <<< "$layout"
echo "Data partition: starts at sector $start, $sectors sectors"
data="$(mktemp)"
mount_point="$(mktemp -d)"
trap 'sudo umount "$mount_point" 2> /dev/null || true; rm -rf "$data" "$mount_point"' EXIT
dd if="$stick" of="$data" bs=512 skip="$start" count="$sectors" status=none

echo "--- exFAT check"
fsck.exfat -n "$data"

echo "--- reading the image back with the kernel's exFAT driver"
sudo mount -t exfat -o loop,ro "$data" "$mount_point"
ls -l "$mount_point" "$mount_point/$folder"
expected="$(sha256sum "$image" | cut -d' ' -f1)"
actual="$(sha256sum "$mount_point/$folder/$name" | cut -d' ' -f1)"
settings="$(cat "$mount_point/ventoy/ventoy.json")"
sudo umount "$mount_point"
echo "image:        $expected"
echo "on the stick: $actual"
[[ "$expected" == "$actual" ]]

echo "--- Ventoy's settings"
echo "$settings"
# Every "control" array in the file, whichever way of starting it is for,
# must set the search root to the images folder.
python3 -c '
import json, sys
settings = json.loads(sys.argv[1])
controls = {key: value for key, value in settings.items() if key == "control" or key.startswith("control_")}
if "control" not in controls:
    sys.exit("ventoy.json has no \"control\" array")
for key, items in controls.items():
    roots = [item["VTOY_DEFAULT_SEARCH_ROOT"] for item in items if "VTOY_DEFAULT_SEARCH_ROOT" in item]
    if roots != ["/" + sys.argv[2]]:
        sys.exit(f"{key} sets the search root to {roots}, expected /{sys.argv[2]}")
print("ok: the boot menu is limited to /" + sys.argv[2])
' "$settings" "$folder"

for firmware in bios uefi; do
    echo "--- booting the stick ($firmware)"
    "$here/boot-stick.sh" "$stick" "$firmware" "$out" "$marker" ${other:+"$other"}
done
