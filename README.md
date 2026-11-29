# BootPilot

An Android app that makes bootable USB drives from a phone, without root and
without a computer. Flutter UI, Rust core, Kotlin platform layer. GPLv3. No
Play Services, no telemetry, no accounts.

The specification is in [docs/spec.pdf](docs/spec.pdf).

## Status

Milestones M1 to M3 of the spec are implemented:

- **M1** — list USB mass-storage drives, ask for access, and have the Rust
  core identify the drive over SCSI (vendor, product, exact capacity, sector
  size, removable flag) and decide whether it may be written.
- **M2** — write a hybrid ISO or disk image to the drive raw, then read it
  back and compare SHA-256. Writing waits for the confirm-wipe screen, runs
  under a `connectedDevice` foreground service, and can be resumed after an
  unplug or after the app was killed.
- **M3** — make a Ventoy multiboot drive: MBR layout, exFAT data partition,
  Ventoy 1.1.18 boot images. Images are copied onto it as files, listed and
  deleted, without reformatting. Ventoy is not part of this repository or
  the app: the user supplies the official release archive and the core
  checks its SHA-256 before using it.

What is tested, and how:

- On a desktop, against sparse files: the SCSI layer, the flash jobs, the
  exFAT formatter and driver (every volume is also examined by the system's
  exFAT checker), and the Ventoy layout.
- In CI, in virtual machines: the app in an Android VM writes a virtual USB
  drive, raw and as a multiboot drive, and the result is booted in a
  virtual PC in BIOS and UEFI mode.
- In CI, with Linux's exFAT checker and driver as the judge: an image
  larger than 4 GiB, an image split across gaps, a drive filled to the last
  cluster, and drives made by Ventoy's own installer.

**None of it has been confirmed on a phone with a real USB drive, or on a
real computer's firmware.**

Not built yet: downloader and catalog (M4), wizard and laptop advisor (M5),
on-device planner (M6), release hardening (M7). Multiboot drives are made
in MBR style only. A Ventoy drive made elsewhere in GPT style is recognised
and reported as not supported yet: its images cannot be listed, added to or
deleted, and it is only erased through the confirm-wipe screen.

## Layout

| Path | Contents |
| --- | --- |
| `core/crates/usbio` | `BlockDevice` trait, SCSI over USB Bulk-Only Transport, the `nusb` transport, the device safety rules |
| `core/crates/disk` | MBR partition tables, exFAT (format, list, add, delete), and the sparse-file block device used by tests |
| `core/crates/ventoy` | Ventoy release archive reader, drive layout, image library |
| `core/crates/jobs` | Job state machines: confirm gate, raw write and resume, multiboot setup and copy, read-back verify |
| `core/crates/api` | flutter_rust_bridge surface, the only crate that knows about the bridge |
| `app/lib` | Flutter UI; `app/lib/bridge` is generated |
| `app/android` | Kotlin: USB permission and connection, foreground service, file picker |
| `tools` | Policy and APK size checks, bridge regeneration, and `virtual-usb/`: the virtual machine tests |

## Safety rules enforced in Rust

- Only removable drives with 512-byte sectors are written. Drives over
  512 GiB are refused; drives over 128 GiB carry a warning. The facts come
  from the drive (SCSI INQUIRY and READ CAPACITY), not from the UI.
- A job writes nothing until the last four digits of the drive's capacity in
  bytes have been typed and checked by the core.
- Every flash is read back and compared by SHA-256. An image copied to a
  multiboot drive becomes visible only after its read-back matches.
- The Ventoy archive is used only if its SHA-256 equals the pinned value.
- Failures are typed, with a recovery hint. Nothing falls back silently.

## Building

Requirements: Flutter 3.44 (stable), JDK 17, Android SDK with NDK
28.2.13676358, Rust (stable) with the Android target and cargo-ndk:

```sh
rustup target add aarch64-linux-android
cargo install cargo-ndk@4.1.2 --locked
```

Then:

```sh
cd core && cargo test                      # core tests, no hardware needed
                                           # BOOTPILOT_REQUIRE_FSCK=1 makes a missing exFAT checker a failure
                                           # BOOTPILOT_VENTOY_ARCHIVE=<file> also tests the real Ventoy release
cd app  && flutter analyze && flutter test
cd app  && flutter build apk --release --target-platform android-arm64
```

Gradle builds the Rust core itself (task `cargoBuildCore`). The APK is
arm64-v8a only and lands in `app/build/app/outputs/flutter-apk/`.

Release builds are signed with the key described in `app/android/key.properties`
(`storeFile`, `storePassword`, `keyAlias`, `keyPassword`) when that file
exists, and with the debug key otherwise.

After changing `core/crates/api/src/api.rs`, regenerate the bindings with
`tools/generate_bridge.sh`.

### Working from an exFAT or FAT drive on macOS

macOS writes `._*` companion files next to everything on these volumes. The
Gradle build detects this and keeps its build directory in
`~/Library/Caches/bootpilot-build-*`, copying the finished APK back.
`flutter test` has no such escape; if it crashes on a `._*` file, delete them
first:

```sh
find app/lib app/test app/build -name '._*' -delete
```

## License

GPL-3.0-only. See [LICENSE](LICENSE).
