# BootPilot

An Android app that makes bootable USB drives from a phone, without root and
without a computer. Flutter UI, Rust core, Kotlin platform layer. GPLv3. No
Play Services, no telemetry, no accounts.

The specification is in [docs/spec.pdf](docs/spec.pdf).

## Status

Milestones M1 and M2 of the spec are implemented:

- **M1** — list USB mass-storage drives, ask for access, and have the Rust
  core identify the drive over SCSI (vendor, product, exact capacity, sector
  size, removable flag) and decide whether it may be written.
- **M2** — write a hybrid ISO or disk image to the drive raw, then read it
  back and compare SHA-256. Writing waits for the confirm-wipe screen, runs
  under a `connectedDevice` foreground service, and can be resumed after an
  unplug or after the app was killed.

Everything above is covered by tests that run on a desktop. **None of it has
been run on a phone or a real USB drive yet.**

Not built yet: Ventoy multiboot (M3), downloader and catalog (M4), wizard and
laptop advisor (M5), on-device planner (M6), release hardening (M7).

## Layout

| Path | Contents |
| --- | --- |
| `core/crates/usbio` | `BlockDevice` trait, SCSI over USB Bulk-Only Transport, the `nusb` transport, the device safety rules |
| `core/crates/disk` | Sparse-file emulated block device used by tests |
| `core/crates/jobs` | Flash job state machine: confirm gate, write, verify, resume |
| `core/crates/api` | flutter_rust_bridge surface, the only crate that knows about the bridge |
| `app/lib` | Flutter UI; `app/lib/bridge` is generated |
| `app/android` | Kotlin: USB permission and connection, foreground service, file picker |
| `tools` | Policy and APK size checks, bridge regeneration |

## Safety rules enforced in Rust

- Only removable drives with 512-byte sectors are written. Drives over
  512 GiB are refused; drives over 128 GiB carry a warning. The facts come
  from the drive (SCSI INQUIRY and READ CAPACITY), not from the UI.
- A job writes nothing until the last four digits of the drive's capacity in
  bytes have been typed and checked by the core.
- Every flash is read back and compared by SHA-256.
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
