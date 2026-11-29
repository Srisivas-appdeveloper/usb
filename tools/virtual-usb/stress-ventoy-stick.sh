#!/usr/bin/env bash
# Puts the multiboot code under strain on image files and has Linux judge
# the result: after every step the data partition must pass fsck.exfat, its
# images folder must hold exactly the expected files, and the kernel's exFAT
# driver must read each of them back with the SHA-256 of the image it was
# copied from.
#
#   1. an image larger than 4 GiB (the size of a Windows 11 ISO);
#   2. fragmentation: three images, the middle one deleted, then one that
#      fits neither in the gap nor in the space after the last image;
#   3. a nearly full drive: an image that fits exactly, and images one
#      cluster and one byte too big, which must be refused with the drive
#      left byte for byte as it was;
#   4. a drive that also holds files and folders of the user's, written by
#      Linux: after an image is added, added in pieces, deleted, and after
#      a refused image, every file and folder outside the images folder
#      must have the name, size, time and contents it had;
#   5. the boot menu: a second bootable image lies outside the images
#      folder under a name that sorts first. The stick must start the image
#      in the folder, in BIOS and in UEFI mode. As a control, the same stick
#      without the setting that limits the menu must start the other one;
#   6. drives made by Ventoy's own installer: one in GPT style, which must
#      be reported as not supported and left untouched, and one in MBR
#      style with an image in its top folder, as Ventoy's users keep them.
#      It must take an image, show only that one in the menu from then on,
#      and after the images outside the folder were moved into it, start
#      the one that was moved.
#
#     tools/virtual-usb/stress-ventoy-stick.sh TOOL VENTOY.tar.gz WORK_DIR BOOTABLE.iso MARKER OTHER.iso OTHER_MARKER
#
# TOOL is the built `ventoy_stick` example. The images are sparse files, so
# the run needs little disk space and time. BOOTABLE.iso and OTHER.iso are
# test images from make-test-iso.sh, MARKER and OTHER_MARKER what each
# prints when it boots.
#
# Needs: exfatprogs, parted, qemu-system-x86, ovmf, socat, and sudo for loop
# devices and mounting.
set -euo pipefail

tool="$(realpath "${1:?the built ventoy_stick tool}")"
archive="$(realpath "${2:?the Ventoy release archive}")"
work="${3:?working directory}"
bootable="$(realpath "${4:?a bootable test image}")"
marker="${5:?marker the test image prints when it boots}"
other="$(realpath "${6:?a second bootable test image}")"
other_marker="${7:?marker the second test image prints when it boots}"
folder=BootPilot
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

# attach STICK ro|rw
# Has fsck.exfat check the stick's data partition, then mounts it with the
# kernel's exFAT driver at $mount_point.
attach() {
    local offset size
    read -r offset size <<< "$(data_partition "$1")"
    loop="$(sudo losetup --find --show --offset "$offset" --sizelimit "$size" "$1")"
    sudo fsck.exfat -n "$loop"
    sudo mount -t exfat -o "$2,uid=$(id -u),gid=$(id -g)" "$loop" "$mount_point"
}

detach() {
    sudo umount "$mount_point"
    # A second look after Linux has written to it.
    sudo fsck.exfat -n "$loop"
    sudo losetup -d "$loop"
    loop=""
}

# check_stick STICK NAME=IMAGE...
# The stick's data partition is clean and its images folder holds exactly
# the named files, each equal to its image.
check_stick() {
    local stick="$1"
    shift
    attach "$stick" ro

    local listed expected
    listed="$(ls -A "$mount_point/$folder" | sort)"
    expected="$(printf '%s\n' "$@" | cut -d= -f1 | sort)"
    ls -l "$mount_point" "$mount_point/$folder"
    [[ "$listed" == "$expected" ]] \
        || fail "the images folder holds [$listed], expected [$expected]"
    local pair name image
    for pair in "$@"; do
        [[ -n "$pair" ]] || continue
        name="${pair%%=*}"
        image="${pair#*=}"
        [[ "$(sha "$mount_point/$folder/$name")" == "$(sha "$image")" ]] \
            || fail "$name on the stick differs from $image"
        echo "ok: $name reads back with the SHA-256 of $image"
    done
    detach
}

# only_ours STICK
# The top folder of a stick made here holds the images folder and Ventoy's
# settings folder, and nothing else.
only_ours() {
    attach "$1" ro
    local top
    top="$(ls -A "$mount_point" | sort | tr '\n' ' ')"
    detach
    [[ "$top" == "$folder ventoy " ]] || fail "the top folder holds [$top]"
}

# users_files STICK OUT
# Writes down everything on the stick outside the images folder, as Linux
# sees it: each file and folder with its size and time, and the SHA-256 of
# each file. Ventoy's settings file is left out; check-ventoy-stick.sh
# looks at it.
users_files() {
    attach "$1" ro
    (
        cd "$mount_point"
        # The top folder itself has no time of its own on exFAT.
        find . -mindepth 1 -path "./$folder" -prune -o -path ./ventoy/ventoy.json -prune \
            -o -printf '%y %s %T@ %p\n' | sort
        find . -path "./$folder" -prune -o -path ./ventoy/ventoy.json -prune \
            -o -type f -print0 | sort -z | xargs -0 sha256sum
    ) > "$2"
    detach
}

# unchanged STICK BEFORE WHAT
# Everything outside the images folder is as it was written down in BEFORE.
unchanged() {
    users_files "$1" now.txt
    diff -u "$2" now.txt || fail "$3 changed files outside the images folder"
    echo "ok: after $3, all $(grep -c '^f ' "$2") files and $(grep -c '^d ' "$2") folders outside the images folder are as they were"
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
only_ours big.img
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

step "4. A drive that also holds the user's own files"
"$tool" make mixed.img 512 "$archive" small.iso
attach mixed.img rw
mkdir -p "$mount_point/Documents/2026/letters" "$mount_point/Empty folder" \
    "$mount_point/ventoy/theme"
random_file "$mount_point/holiday.jpg" $((7 * MIB + 123))
random_file "$mount_point/Documents/thesis.odt" $((3 * MIB))
random_file "$mount_point/Documents/2026/letters/to the bank.txt" 4321
random_file "$mount_point/Documents/2026/Übersicht – été.ods" 70000
random_file "$mount_point/backup.iso" $((9 * MIB))
random_file "$mount_point/small.iso" 1000
random_file "$mount_point/ventoy/theme/theme.txt" 2000
: > "$mount_point/empty.txt"
# Three hundred small files in the top folder: at five entries each that is
# more than its first cluster holds, so the top folder BootPilot reads is
# one that Linux has grown.
for index in $(seq 1 300); do
    random_file "$mount_point/a note with a rather long name, number $index.txt" 300
done
touch -d '2021-03-04 05:06:08' "$mount_point/holiday.jpg" "$mount_point/Documents"
detach
users_files mixed.img before.txt
cat before.txt
listing="$("$tool" list mixed.img)"
echo "$listing"
[[ "$listing" == *"loose $((9 * MIB)) backup.iso"* && "$listing" == *"loose 1000 small.iso"* ]] \
    || fail "the images in the top folder must be reported as outside the folder"
[[ "$listing" != *"holiday.jpg"* && "$listing" != *"thesis"* ]] \
    || fail "files of the user's must not be listed as images"

random_file second.iso $((40 * MIB))
"$tool" add mixed.img second.iso
unchanged mixed.img before.txt "adding an image"
check_stick mixed.img small.iso=small.iso second.iso=second.iso

# Fill all but 30 MiB, delete the 40 MiB image, add one of 60 MiB: it fits
# only in two pieces, around what the user's files and the filler occupy.
random_file filler.iso $(($(free_bytes mixed.img) - 30 * MIB))
"$tool" add mixed.img filler.iso
"$tool" delete mixed.img second.iso
unchanged mixed.img before.txt "deleting an image"
random_file pieces.iso $((60 * MIB))
"$tool" add mixed.img pieces.iso
unchanged mixed.img before.txt "adding an image in pieces"
check_stick mixed.img small.iso=small.iso filler.iso=filler.iso pieces.iso=pieces.iso

random_file too-big.iso $(($(free_bytes mixed.img) + 1))
refuse NO_SPACE mixed.img too-big.iso
# A name in the top folder is not a name in the images folder: the user's
# backup.iso cannot be deleted through BootPilot, and an image of that name
# can be added beside it.
before="$(sha mixed.img)"
if output="$("$tool" delete mixed.img backup.iso)"; then
    fail "deleting a file outside the images folder was accepted"
fi
echo "$output"
[[ "$output" == "error IMAGE_NOT_FOUND:"* && "$(sha mixed.img)" == "$before" ]] \
    || fail "deleting outside the images folder must be refused and change nothing"
for name in pieces.iso filler.iso small.iso; do
    "$tool" delete mixed.img "$name"
done
unchanged mixed.img before.txt "deleting every image"
check_stick mixed.img ""
listing="$("$tool" list mixed.img)"
echo "$listing"
[[ "$listing" == *$'\nimages 0\n'* ]] || fail "no image should be left in the folder"
rm mixed.img second.iso filler.iso pieces.iso too-big.iso before.txt now.txt

step "5. The boot menu shows the images folder and nothing else"
"$tool" make menu.img 512 "$archive" "$bootable" zz-wanted.iso
attach menu.img rw
# Sorts before anything in the images folder, by name and by path.
cp "$other" "$mount_point/0-outside.iso"
random_file "$mount_point/notes.txt" 5000
detach
"$here/check-ventoy-stick.sh" menu.img "$bootable" zz-wanted.iso boot/menu "$marker" "$other_marker"
echo "--- control: without the setting, the image outside the folder starts"
cp --sparse=always menu.img control.img
attach control.img rw
rm "$mount_point/ventoy/ventoy.json"
detach
"$here/boot-stick.sh" control.img bios boot/control "$other_marker" "$marker"
"$here/boot-stick.sh" control.img uefi boot/control "$other_marker" "$marker"
rm menu.img control.img

step "6. Drives made by Ventoy's own installer"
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
# As a user of Ventoy keeps it: an image and a file in the top folder.
attach theirs-mbr.img rw
cp "$other" "$mount_point/0-theirs.iso"
random_file "$mount_point/notes.txt" 5000
detach
users_files theirs-mbr.img before.txt
listing="$("$tool" list theirs-mbr.img)"
echo "$listing"
[[ "$listing" == "state ready"* ]] \
    || fail "an MBR-style drive made by Ventoy must be recognised"
[[ "$listing" == *"menu whole-drive"* && "$listing" == *" 0-theirs.iso"* ]] \
    || fail "the image in its top folder must be reported, and the menu as not limited"
"$here/boot-stick.sh" theirs-mbr.img bios boot/theirs-before "$other_marker" "$marker"

# An image that cannot fit is refused before the images folder is made.
truncate -s 2G huge.iso
refuse NO_SPACE theirs-mbr.img huge.iso
rm huge.iso

"$tool" add theirs-mbr.img "$bootable" bootpilot-test.iso
# The settings folder is new; everything that was there is as it was.
users_files theirs-mbr.img now.txt
diff -u before.txt <(grep -v -x -E 'd [0-9]+ [0-9.]+ \./ventoy' now.txt) \
    || fail "adding an image changed files outside the images folder"
"$here/check-ventoy-stick.sh" theirs-mbr.img "$bootable" bootpilot-test.iso boot/theirs "$marker" "$other_marker"

echo "--- moving the image that was outside into the folder"
"$tool" move theirs-mbr.img
listing="$("$tool" list theirs-mbr.img)"
echo "$listing"
[[ "$listing" != *$'\nloose '* && "$listing" == *"menu limited"* ]] \
    || fail "no image should be left outside the folder"
check_stick theirs-mbr.img bootpilot-test.iso="$bootable" 0-theirs.iso="$other"
attach theirs-mbr.img ro
[[ "$(sha "$mount_point/notes.txt")" == "$(grep ' ./notes.txt$' before.txt | tail -1 | cut -d' ' -f1)" ]] \
    || fail "moving the images changed notes.txt"
[[ ! -e "$mount_point/0-theirs.iso" ]] || fail "the moved image is still in the top folder"
detach
# In the folder it sorts first, so now it is the one that starts.
for firmware in bios uefi; do
    "$here/boot-stick.sh" theirs-mbr.img "$firmware" boot/theirs-moved "$other_marker" "$marker"
done

printf '\nPASS: all stress checks\n'
