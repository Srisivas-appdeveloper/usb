#!/usr/bin/env bash
# Checks a Ventoy stick image from the outside, with nothing of BootPilot
# involved:
#
#   1. the data partition passes the system's exFAT checker;
#   2. the kernel's exFAT driver reads the image file back unchanged;
#   3. the stick boots in a virtual PC, in BIOS and in UEFI mode, far enough
#      that Ventoy starts the image and the image prints its marker.
#
#     tools/virtual-usb/check-ventoy-stick.sh STICK.img IMAGE.iso NAME_ON_STICK OUT_DIR MARKER
#
# Needs: exfatprogs, qemu-system-x86, ovmf, socat, and sudo for mounting.
set -euo pipefail

stick="${1:?stick image}"
image="${2:?the image that was copied onto it}"
name="${3:?file name of the image on the stick}"
out="${4:?output directory}"
marker="${5:?marker the image prints when it boots}"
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
ls -l "$mount_point"
expected="$(sha256sum "$image" | cut -d' ' -f1)"
actual="$(sha256sum "$mount_point/$name" | cut -d' ' -f1)"
sudo umount "$mount_point"
echo "image:        $expected"
echo "on the stick: $actual"
[[ "$expected" == "$actual" ]]

for firmware in bios uefi; do
    echo "--- booting the stick ($firmware)"
    "$here/boot-stick.sh" "$stick" "$firmware" "$out" "$marker"
done
