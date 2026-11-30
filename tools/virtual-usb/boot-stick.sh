#!/usr/bin/env bash
# Boots a stick image in a virtual PC and waits for a marker on its serial
# port.
#
#     tools/virtual-usb/boot-stick.sh STICK.img bios|uefi OUT_DIR MARKER [OTHER_MARKER]
#
# OTHER_MARKER is what an image prints that must not start: if it appears,
# the run fails at once and says so.
#
# The image is attached as a USB mass-storage device, the way the real
# stick reaches a real computer. Enter is pressed every few seconds, which
# takes the first entry of a boot menu such as Ventoy's. A screenshot of
# the display is kept from each round, so a failure can be looked at.
#
# Needs: qemu-system-x86, socat, and for uefi the ovmf package.
set -euo pipefail

stick="${1:?usage: boot-stick.sh STICK.img bios|uefi OUT_DIR MARKER [OTHER_MARKER]}"
firmware="${2:?bios or uefi}"
out="${3:?output directory}"
marker="${4:?marker to wait for}"
other="${5:-}"
timeout_seconds="${BOOT_TIMEOUT:-240}"

mkdir -p "$out"
serial="$out/serial-$firmware.log"
monitor="$(mktemp -u)"
: > "$serial"

# Boot a copy: firmware and boot loaders may write to the drive.
work="$(mktemp)"
cp --sparse=always "$stick" "$work"
trap 'kill "$qemu_pid" 2> /dev/null || true; rm -f "$work" "$monitor"' EXIT

flags=(
    -m 2048
    -display none
    -vga std
    -serial "file:$serial"
    -monitor "unix:$monitor,server,nowait"
    -device qemu-xhci,id=xhci
    -drive "if=none,id=stick,file=$work,format=raw"
    -device usb-storage,bus=xhci.0,drive=stick,removable=on,bootindex=0
    -no-reboot
)
if [[ -w /dev/kvm ]]; then
    flags+=(-accel kvm -cpu host)
else
    flags+=(-accel tcg -cpu max)
fi
if [[ "$firmware" == uefi ]]; then
    for candidate in /usr/share/OVMF/OVMF_CODE_4M.fd /usr/share/OVMF/OVMF_CODE.fd /usr/share/ovmf/OVMF.fd; do
        if [[ -f "$candidate" ]]; then
            flags+=(-drive "if=pflash,format=raw,readonly=on,file=$candidate")
            break
        fi
    done
fi

qemu-system-x86_64 "${flags[@]}" &
qemu_pid=$!

deadline=$((SECONDS + timeout_seconds))
round=0
while ((SECONDS < deadline)); do
    sleep 5
    if [[ -n "$other" ]] && grep -q "$other" "$serial"; then
        echo "FAIL ($firmware): the image that prints \"$other\" started, not the one expected" >&2
        exit 1
    fi
    if grep -q "$marker" "$serial"; then
        echo "PASS ($firmware): \"$marker\" appeared on the serial port after ${SECONDS}s"
        exit 0
    fi
    if ! kill -0 "$qemu_pid" 2> /dev/null; then
        break
    fi
    round=$((round + 1))
    {
        echo "screendump $out/screen-$firmware-$(printf '%02d' "$round").ppm"
        echo "sendkey ret"
    } | socat - "unix-connect:$monitor" > /dev/null 2>&1 || true
done

echo "FAIL ($firmware): \"$marker\" did not appear within ${timeout_seconds}s" >&2
echo "--- serial output ---" >&2
tail -c 2000 "$serial" >&2 || true
exit 1
