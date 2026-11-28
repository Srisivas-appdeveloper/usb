#!/usr/bin/env bash
# Builds a small hybrid ISO for the virtual drive tests.
#
#     tools/virtual-usb/make-test-iso.sh OUT.iso [PAYLOAD_MIB] [MARKER]
#
# grub-mkrescue produces an image that is both an ISO 9660 filesystem and a
# disk with a boot sector, like the installer images Linux distributions
# publish. When it boots it prints MARKER on the first serial port, which is
# how a test knows that this image, and not something else, started.
#
# A file of random bytes (PAYLOAD_MIB, default 96) makes the image large
# enough to cross one of the writer's 64 MiB checkpoints and impossible to
# match by accident.
#
# Needs: grub-common, grub-pc-bin, grub-efi-amd64-bin, xorriso, mtools.
set -euo pipefail

out="${1:?usage: make-test-iso.sh OUT.iso [PAYLOAD_MIB] [MARKER]}"
payload_mib="${2:-96}"
marker="${3:-BOOTPILOT_TEST_IMAGE_BOOTED}"
root="$(mktemp -d)"
trap 'rm -rf "$root"' EXIT

mkdir -p "$root/boot/grub"
cat > "$root/boot/grub/grub.cfg" <<GRUB
serial --unit=0 --speed=115200
terminal_output console serial
set timeout=0
menuentry "BootPilot test image" {
    echo "$marker"
    sleep 5
    halt
}
GRUB
head -c $((payload_mib * 1024 * 1024)) /dev/urandom > "$root/payload.bin"

grub-mkrescue -o "$out" "$root" > /dev/null 2>&1

signature="$(od -An -tx1 -j510 -N2 "$out" | tr -d ' \n')"
[[ "$signature" == 55aa ]] || { echo "The ISO has no boot signature (found $signature)" >&2; exit 1; }
echo "Built $out: $(stat -c %s "$out") bytes, sha256 $(sha256sum "$out" | cut -d' ' -f1)"
