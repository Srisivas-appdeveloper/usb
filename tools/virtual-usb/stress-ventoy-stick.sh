#!/usr/bin/env bash
# Puts the multiboot code under strain on image files and has Linux judge
# the result: after every step the data partition must pass fsck.exfat, hold
# exactly the expected files, and the kernel's exFAT driver must read each
# of them back with the SHA-256 of the image it was copied from.
#
#   1. an image larger than 4 GiB (the size of a Windows 11 ISO);
#   2. fragmentation: three images, the middle one deleted, then one that
#      fits neither in the gap nor in the space after the last image;
#   3. a nearly full drive: an image that fits exactly, and images one
#      cluster and one byte too big, which must be refused with the drive
#      left byte for byte as it was;
#   4. drives made by Ventoy's own installer: one in GPT style, which must
#      be reported as not supported and left untouched, and one in MBR
#      style, which must take an image and then boot it.
#
#     tools/virtual-usb/stress-ventoy-stick.sh TOOL VENTOY.tar.gz WORK_DIR BOOTABLE.iso MARKER
#
# TOOL is the built `ventoy_stick` example. The images are sparse files, so
# the run needs little disk space and time. BOOTABLE.iso and MARKER are a
# test image from make-test-iso.sh and what it prints when it boots.
#
# Needs: exfatprogs, parted, qemu-system-x86, ovmf, socat, and sudo for loop
# devices and mounting.
set -euo pipefail

tool="$(realpath "${1:?the built ventoy_stick tool}")"
archive="$(realpath "${2:?the Ventoy release archive}")"
work="${3:?working directory}"
bootable="$(realpath "${4:?a bootable test image}")"
marker="${5:?marker the test image prints when it boots}"
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
mkdir -p "$work"
work="$(realpath "$work")"
cd "$work"

MIB=1048576
loop=""
mount_point="$(mktemp -d)"
cleanup() {
    sudo umount "$mount_point" 2> /dev/null || true
    [[ -n "$loop" ]] && sudo losetup -d "$loop" 2> /dev/null || true
    rmdir "$mount_point" 2> /dev/null || true
}
trap cleanup EXIT

step() { printf '\n=== %s\n' "$*"; }
fail() {
    echo "FAIL: $*" >&2
    exit 1
}
sha() { sha256sum "$1" | cut -d' ' -f1; }
free_bytes() { "$tool" list "$1" | awk '$1 == "free" { print $2 }'; }

# A file of SIZE bytes filled with random data.
random_file() {
    head -c "$2" /dev/urandom > "$1"
}

# Start (bytes) and size (bytes) of the first partition in the stick's MBR.
data_partition() {
    python3 -c '
import struct, sys
sector = open(sys.argv[1], "rb").read(512)
start, sectors = struct.unpack_from("<II", sector, 454)
print(start * 512, sectors * 512)
' "$1"
}

# check_stick STICK NAME=IMAGE...
# The stick's data partition is clean and holds exactly the named files,
# each equal to its image.
check_stick() {
    local stick="$1"
    shift
    local offset size
    read -r offset size <<< "$(data_partition "$stick")"
    loop="$(sudo losetup --find --show --read-only \
        --offset "$offset" --sizelimit "$size" "$stick")"
    sudo fsck.exfat -n "$loop"
    sudo mount -t exfat -o ro "$loop" "$mount_point"

    local listed expected
    listed="$(ls -A "$mount_point" | sort)"
    expected="$(printf '%s\n' "$@" | cut -d= -f1 | sort)"
    ls -l "$mount_point"
    [[ "$listed" == "$expected" ]] \
        || fail "the stick holds [$listed], expected [$expected]"
    local pair name image
    for pair in "$@"; do
        name="${pair%%=*}"
        image="${pair#*=}"
        [[ "$(sha "$mount_point/$name")" == "$(sha "$image")" ]] \
            || fail "$name on the stick differs from $image"
        echo "ok: $name reads back with the SHA-256 of $image"
    done
    sudo umount "$mount_point"
    sudo losetup -d "$loop"
    loop=""
}

# refuse CODE STICK IMAGE [NAME]
# Adding the image fails with the given error code and changes no byte of
# the stick.
refuse() {
    local code="$1" stick="$2"
    shift 2
    local before output
    before="$(sha "$stick")"
    if output="$("$tool" add "$stick" "$@")"; then
        fail "adding $1 was accepted: $output"
    fi
    echo "$output"
    [[ "$output" == "error $code:"* ]] || fail "expected error $code"
    [[ "$(sha "$stick")" == "$before" ]] \
        || fail "the refused image changed the stick"
    echo "ok: refused with $code, the stick is byte for byte as it was"
}

random_file small.iso $((5 * MIB))

step "1. An image larger than 4 GiB"
# 6.5 GB with data at the start, on both sides of the 4 GiB line and at the
# end; the rest is a hole.
truncate -s 6500000123 big.iso
dd if=/dev/urandom of=big.iso bs=$MIB count=3 conv=notrunc status=none
dd if=/dev/urandom of=big.iso bs=$MIB seek=4095 count=2 conv=notrunc status=none
dd if=/dev/urandom of=big.iso bs=$MIB seek=6197 count=1 conv=notrunc status=none
"$tool" make big.img 8192 "$archive" small.iso
"$tool" add big.img big.iso Win11_25H2_English_x64.iso
"$tool" list big.img
check_stick big.img small.iso=small.iso Win11_25H2_English_x64.iso=big.iso
rm big.img big.iso

step "2. Fragmentation"
random_file a.iso $((60 * MIB))
random_file b.iso $((30 * MIB))
"$tool" make frag.img 256 "$archive" a.iso
"$tool" add frag.img b.iso
# The third image leaves 20 MiB after it.
random_file c.iso $(($(free_bytes frag.img) - 20 * MIB))
"$tool" add frag.img c.iso
check_stick frag.img a.iso=a.iso b.iso=b.iso c.iso=c.iso
"$tool" delete frag.img b.iso
free_before="$(free_bytes frag.img)"
# 45 MiB fits neither in the 30 MiB gap nor in the 20 MiB at the end, so it
# can only be stored in two pieces.
random_file d.iso $((45 * MIB))
"$tool" add frag.img d.iso
"$tool" list frag.img
check_stick frag.img a.iso=a.iso c.iso=c.iso d.iso=d.iso
"$tool" delete frag.img d.iso
[[ "$(free_bytes frag.img)" == "$free_before" ]] \
    || fail "deleting the split image did not give all its space back"
check_stick frag.img a.iso=a.iso c.iso=c.iso
rm frag.img a.iso b.iso c.iso d.iso

step "3. A nearly full drive"
"$tool" make full.img 256 "$archive" small.iso
free="$(free_bytes full.img)"
read -r offset _ <<< "$(data_partition full.img)"
# Byte 109 of an exFAT boot sector is log2 of the sectors per cluster.
cluster="$(python3 -c '
import sys
with open(sys.argv[1], "rb") as stick:
    stick.seek(int(sys.argv[2]) + 109)
    print(512 << stick.read(1)[0])
' full.img "$offset")"
echo "free: $free bytes, cluster: $cluster bytes"
random_file too-big.iso $((free + cluster))
refuse NO_SPACE full.img too-big.iso
truncate -s $((free + 1)) too-big.iso
refuse NO_SPACE full.img too-big.iso one-byte-too-big.iso
check_stick full.img small.iso=small.iso
truncate -s "$free" too-big.iso
mv too-big.iso exact.iso
"$tool" add full.img exact.iso
[[ "$(free_bytes full.img)" == 0 ]] || fail "the drive should be full"
check_stick full.img small.iso=small.iso exact.iso=exact.iso
random_file one-cluster.iso "$cluster"
refuse NO_SPACE full.img one-cluster.iso
rm full.img exact.iso one-cluster.iso

step "4. Drives made by Ventoy's own installer"
mkdir -p ventoy
# The archive holds everything under ./ventoy-VERSION/.
tar -xzf "$archive" -C ventoy --strip-components=2
# install_with_ventoy STICK FLAGS...
install_with_ventoy() {
    local stick="$1"
    shift
    truncate -s 1G "$stick"
    loop="$(sudo losetup --find --show --partscan "$stick")"
    # The installer asks twice whether to go on.
    (cd ventoy && printf 'y\ny\n' | sudo bash Ventoy2Disk.sh -I "$@" "$loop")
    sudo sync
    sudo losetup -d "$loop"
    loop=""
}

echo "--- GPT style"
install_with_ventoy theirs-gpt.img -g
listing="$("$tool" list theirs-gpt.img)"
echo "$listing"
[[ "$listing" == "state unsupported"* && "$listing" == *"not supported yet"* ]] \
    || fail "a GPT-style Ventoy drive must be reported as not supported yet"
refuse VENTOY_GPT_UNSUPPORTED theirs-gpt.img small.iso
before="$(sha theirs-gpt.img)"
if output="$("$tool" delete theirs-gpt.img small.iso)"; then
    fail "deleting from a GPT-style drive was accepted"
fi
echo "$output"
[[ "$output" == "error VENTOY_GPT_UNSUPPORTED:"* && "$(sha theirs-gpt.img)" == "$before" ]] \
    || fail "deleting from a GPT-style drive must be refused and change nothing"

echo "--- MBR style"
install_with_ventoy theirs-mbr.img
listing="$("$tool" list theirs-mbr.img)"
echo "$listing"
[[ "$listing" == "state ready"* ]] \
    || fail "an MBR-style drive made by Ventoy must be recognised"
"$tool" add theirs-mbr.img "$bootable" bootpilot-test.iso
"$here/check-ventoy-stick.sh" theirs-mbr.img "$bootable" bootpilot-test.iso boot "$marker"

printf '\nPASS: all stress checks\n'
