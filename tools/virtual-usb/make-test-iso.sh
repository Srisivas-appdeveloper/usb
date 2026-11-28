#!/usr/bin/env bash
# Builds a small hybrid ISO to flash in the virtual USB test.
#
#     tools/virtual-usb/make-test-iso.sh out.iso
#
# grub-mkrescue produces an image that is both an ISO 9660 filesystem and a
# disk with a boot sector, like the installer images Linux distributions
# publish. A file of random bytes makes it large enough to cross one of the
# writer's 64 MiB checkpoints and impossible to match by accident.
#
# Needs: grub-common, grub-pc-bin, xorriso, mtools.
set -euo pipefail

out="${1:?usage: make-test-iso.sh OUTPUT.iso}"
root="$(mktemp -d)"
trap 'rm -rf "$root"' EXIT

mkdir -p "$root/boot/grub"
cat > "$root/boot/grub/grub.cfg" <<'GRUB'
set timeout=0
menuentry "BootPilot virtual USB test" {
    echo "BootPilot test image"
    halt
}
GRUB
head -c $((96 * 1024 * 1024)) /dev/urandom > "$root/payload.bin"

grub-mkrescue -o "$out" "$root" > /dev/null 2>&1

signature="$(od -An -tx1 -j510 -N2 "$out" | tr -d ' \n')"
[[ "$signature" == 55aa ]] || { echo "The ISO has no boot signature (found $signature)" >&2; exit 1; }
echo "Built $out: $(stat -c %s "$out") bytes, sha256 $(sha256sum "$out" | cut -d' ' -f1)"
