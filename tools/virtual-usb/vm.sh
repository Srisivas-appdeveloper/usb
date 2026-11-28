# shellcheck shell=bash
#
# The Android virtual machine used by the virtual USB test. Sourced, not
# executed:
#
#     source tools/virtual-usb/vm.sh
#
# The guest is LineageOS 23.2 (Android 16) for x86_64, packaged for QEMU by
# jqssun/android-lineage-qemu. It boots from disk over UEFI. A raw image
# file is attached to it as a removable USB mass-storage device: that is the
# "pen drive" BootPilot writes to.
#
# The approach and the QEMU device layout are adapted from EtchDroid's
# appium-tests/scripts (https://github.com/etchdroid/etchdroid, GPL-3.0).

VM_IMAGE_URL="${VM_IMAGE_URL:-https://github.com/jqssun/android-lineage-qemu/releases/download/v2026.08.04/UTM-VM-lineage-23.2-20260804-jqssun-virtio_x86_64.zip}"
VM_IMAGE_SHA256="${VM_IMAGE_SHA256:-9cd6010c42a4d6a5dad60e376edc8edeb260f0d5b5bd3b9dcc878c5b2ee28923}"

VM_DIR="${VM_DIR:?set VM_DIR to a directory for the VM images}"

# Pristine images, used only as backing files.
VM_BASE_DIR="$VM_DIR/base"
# Throwaway overlays, recreated for every run so no guest state survives.
VM_RUN_DIR="$VM_DIR/run"
VM_USB_IMAGE="$VM_RUN_DIR/usb-drive.img"
# Size of the virtual pen drive in bytes. A multiple of 512.
VM_USB_BYTES="${VM_USB_BYTES:-536870912}"

# Downloads and unpacks the guest images unless they are already there.
vm_prepare() {
    local zip extract data image
    if [[ -f "$VM_BASE_DIR/vda.qcow2" && -f "$VM_BASE_DIR/vdb.qcow2" && -f "$VM_BASE_DIR/efi_vars.fd" ]]; then
        echo "Guest images already present in $VM_BASE_DIR"
        return 0
    fi
    mkdir -p "$VM_BASE_DIR"
    zip="$VM_DIR/guest.zip"
    echo "Downloading $VM_IMAGE_URL"
    curl -fL --retry 3 -o "$zip" "$VM_IMAGE_URL"
    echo "$VM_IMAGE_SHA256  $zip" | sha256sum --check --quiet

    # The archive is a UTM bundle; only the three disk images in its Data
    # directory are needed.
    extract="$(mktemp -d "$VM_DIR/extract.XXXXXX")"
    unzip -q -o "$zip" -d "$extract"
    data="$(find "$extract" -maxdepth 3 -type d -name Data | head -1)"
    [[ -n "$data" ]] || { echo "No Data directory in the guest archive" >&2; return 1; }
    for image in vda.qcow2 vdb.qcow2 efi_vars.fd; do
        mv "$data/$image" "$VM_BASE_DIR/$image"
    done
    rm -rf "$extract" "$zip"
    chmod a-w "$VM_BASE_DIR"/*
}

# Creates fresh overlays and an empty virtual pen drive.
vm_reset_disks() {
    local image
    rm -rf "$VM_RUN_DIR"
    mkdir -p "$VM_RUN_DIR"
    for image in vda.qcow2 vdb.qcow2 efi_vars.fd; do
        qemu-img create -q -f qcow2 -b "$VM_BASE_DIR/$image" -F qcow2 "$VM_RUN_DIR/$image"
    done
    # Raw, so the host can compare its bytes with the image afterwards.
    truncate -s "$VM_USB_BYTES" "$VM_USB_IMAGE"
}

vm_find_uefi_code() {
    local candidate
    for candidate in /usr/share/OVMF/OVMF_CODE_4M.fd /usr/share/OVMF/OVMF_CODE.fd \
        /usr/share/qemu/edk2-x86_64-code.fd /usr/share/edk2/x64/OVMF_CODE.fd; do
        if [[ -f "$candidate" ]]; then
            echo "$candidate"
            return 0
        fi
    done
    echo "UEFI firmware (OVMF) not found" >&2
    return 1
}

# Prints the QEMU device flags, one per line. CPU, memory and acceleration
# are left to whoever starts QEMU.
vm_qemu_flags() {
    local uefi
    uefi="$(vm_find_uefi_code)" || return 1
    printf '%s\n' \
        -machine q35 \
        -drive "if=pflash,unit=0,format=raw,readonly=on,file=$uefi" \
        -drive "if=pflash,unit=1,format=qcow2,file=$VM_RUN_DIR/efi_vars.fd" \
        -drive "file=$VM_RUN_DIR/vda.qcow2,if=none,id=vda,format=qcow2" \
        -device virtio-blk-pci,drive=vda,bootindex=0 \
        -drive "file=$VM_RUN_DIR/vdb.qcow2,if=none,id=vdb,format=qcow2" \
        -device virtio-blk-pci,drive=vdb,bootindex=1 \
        -netdev user,id=network,hostfwd=tcp::5556-:5555 \
        -device virtio-net-pci,netdev=network \
        -device virtio-vga \
        -device virtio-rng-pci \
        -device nec-usb-xhci,id=xhci \
        -device usb-ehci,id=ehci \
        -device usb-kbd,bus=xhci.0 \
        -device usb-tablet,bus=xhci.0 \
        -drive "if=none,id=usbstick,file=$VM_USB_IMAGE,format=raw" \
        -device usb-storage,id=usbstick,bus=ehci.0,drive=usbstick,removable=on
}
