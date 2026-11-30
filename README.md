# BootPilot

An Android app that makes bootable USB drives from a phone, without root and
without a computer. Flutter UI, Rust core, Kotlin platform layer. GPLv3. No
Play Services, no telemetry, no accounts.

The specification is in [docs/spec.pdf](docs/spec.pdf).

## Status

Milestones M1 to M5 of the spec are implemented:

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
  the app: the app downloads the official release archive, or the user
  supplies it, and the core checks its SHA-256 before using it.

  The images live in one folder, `/BootPilot`, and `ventoy/ventoy.json`
  tells Ventoy to search only that folder (`VTOY_DEFAULT_SEARCH_ROOT`), so
  the rest of the drive is free for the user's own files. Setting a drive
  up still erases it; files are copied on afterwards. The app lists, adds
  and deletes only inside that folder. A drive whose images lie in its top
  folder, as Ventoy's own installer and earlier versions of this app leave
  them, is shown as it is, with the offer to move them into the folder by
  renaming them. An existing `ventoy.json` keeps all its other settings; one
  that cannot be read, or not be written back exactly, is refused and never
  overwritten.
- **M4** — download images in the app. A bundled catalog
  (`data/catalog.json`) pins the SHA-256 of every file. Downloads run in
  four parallel ranges, continue after the network drops or the app is
  stopped, and are kept only if their SHA-256 matches. Windows 11 comes
  from Microsoft's own download page: the app shows the page, takes the
  link it hands out, and accepts the file only if its hash is one Microsoft
  lists for the current release.
- **M5** — plans, the wizard and the laptop advisor. What the app is asked
  to do is a `plan.json` of two enum fields, an image and a kind of drive
  (`data/schema/plan.schema.json`). The core validates every plan against
  the catalog and the drive before a job starts, and writes the summary,
  warnings and next steps shown about it. Three questions lead to such a
  plan for people who do not know what to pick. The laptop advisor searches
  a bundled list of boot-menu keys (`data/laptops.json`) in which every
  entry is taken from its maker's own pages, quoted in
  `data/laptops.sources.md`.

What is tested, and how:

- On a desktop, against sparse files: the SCSI layer, the flash jobs, the
  exFAT formatter and driver (every volume is also examined by the system's
  exFAT checker), and the Ventoy layout. For the images folder: that after
  an image was added and deleted, no sector outside the folder and the
  space that was free differs, and that every job leaves the user's files
  with the contents they had.
- In CI, in virtual machines: the app in an Android VM writes a virtual USB
  drive, raw and as a multiboot drive, and the result is booted in a
  virtual PC in BIOS and UEFI mode.
- In CI, with Linux's exFAT checker and driver as the judge: an image
  larger than 4 GiB, an image split across gaps, a drive filled to the last
  cluster, and drives made by Ventoy's own installer. A drive that also
  holds files and folders written by Linux must show every one of them
  with the same name, size, time and SHA-256 after images were added and
  deleted. A drive with a bootable image outside the images folder must
  start the one inside it, in BIOS and UEFI mode; without the setting, as
  a control, it starts the other.
- In CI, on GitHub's Windows and macOS runners ("Volumes made by Windows
  and macOS", `tools/foreign-volumes/test.py`): the system formats an
  exFAT volume, in a VHD or a disk image, and fills it through its own
  driver with some thousands of files, long and non-ASCII names, deleted
  files, files in pieces, and what it adds without being asked (System
  Volume Information, `._` files, `.fseventsd`, `.Spotlight-V100`). The
  examination must pass every such volume. The driver then adds, replaces
  and deletes files, among them ones the system wrote, and the system
  mounts the volume again: `chkdsk` or `fsck_exfat` must find nothing, and
  every file must have the contents it should.
- On a desktop, against a local server that drops connections, changes
  files and refuses requests: the downloader.
- In CI, in the Android VM over its real network: the app downloads a
  catalog image and flashes it, and downloads Ventoy to set a drive up.
- On a desktop: the plan validator (what is and is not a plan, the catalog's
  rules, sizes against drives, every text it writes), the wizard's rules,
  and the advisor's search.
- In CI, by fuzzing (`tools/fuzz.sh`, targets in `core/fuzz`): damaged and
  hostile drives, partition tables, USB devices that answer the protocol
  with nonsense, plans and captured links. The code that reads them must
  answer with a typed error: no panic, no endless loop, no absurd
  allocation, and no write outside the partition, which the fuzz drive
  itself checks on every write. Every operation that changes a volume is
  held to more: it is refused with not one sector written, or it succeeds
  and then every file outside its own folder is where and what it was,
  every changed sector is one it had business with, and `fsck.exfat` finds
  nothing wrong with the result. The "Long fuzz run" workflow does this
  for half an hour per target, weekly and on pull requests labelled
  `long-fuzz`.
- Weekly, `tools/check_catalog.py` asks the publishers' servers whether the
  catalog still matches.

**None of it has been confirmed on a phone with a real USB drive, or on a
real computer's firmware. The Windows 11 link capture has not been run
against Microsoft's page at all: it needs a phone.**

Not built yet: on-device planner (M6), release hardening (M7). There is no
release yet. The catalog is the one bundled with the app; it is
not refreshed over the network. Multiboot drives are made
in MBR style only. A Ventoy drive made elsewhere in GPT style is recognised
and reported as not supported yet: its images cannot be listed, added to or
deleted, and it is only erased through the confirm-wipe screen. Only the
images folder itself is managed: images in folders inside it are started
by Ventoy but not listed by the app.

## Layout

| Path | Contents |
| --- | --- |
| `core/crates/usbio` | `BlockDevice` trait, SCSI over USB Bulk-Only Transport, the `nusb` transport, the device safety rules |
| `core/crates/disk` | MBR partition tables, exFAT (format; list, add, delete and move in the top folder and the folders in it), and the sparse-file block device used by tests |
| `core/crates/ventoy` | Ventoy release archive reader, drive layout, the images folder, the one setting in `ventoy.json` |
| `core/crates/download` | Resumable HTTP downloads in parallel ranges, SHA-256 verification, the downloads folder |
| `core/crates/catalog` | The bundled catalog and its rules, including which captured links are accepted |
| `data/catalog.json` | The catalog: names, addresses, sizes and SHA-256 values |
| `core/crates/plan` | The `plan.json` contract and validator, the wizard's rules, the laptop advisor's search |
| `data/schema/plan.schema.json` | The contract as a JSON Schema, generated from the catalog and checked by a test |
| `data/laptops.json`, `data/laptops.sources.md` | The laptop advisor's list, and the makers' pages each entry is quoted from |
| `core/crates/jobs` | Job state machines: confirm gate, raw write and resume, multiboot setup and copy, read-back verify |
| `core/crates/api` | flutter_rust_bridge surface, the only crate that knows about the bridge |
| `app/lib` | Flutter UI; `app/lib/bridge` is generated |
| `app/android` | Kotlin: USB permission and connection, flash service, download keeper, Microsoft link capture, file picker |
| `core/fuzz` | Fuzz targets and their seed inputs; built on their own with a nightly toolchain |
| `tools` | Policy and APK size checks, bridge regeneration, the catalog checker, `virtual-usb/`: the virtual machine tests, and `foreign-volumes/`: the test against volumes made by Windows and macOS |

## Safety rules enforced in Rust

- Only removable drives with 512-byte sectors are written. Drives over
  512 GiB are refused; drives over 128 GiB carry a warning. The facts come
  from the drive (SCSI INQUIRY and READ CAPACITY), not from the UI.
- A job writes nothing until the last four digits of the drive's capacity in
  bytes have been typed and checked by the core.
- Every flash is read back and compared by SHA-256. An image copied to a
  multiboot drive becomes visible only after its read-back matches.
- The Ventoy archive is used only if its SHA-256 equals the pinned value.
- A download is kept only if its SHA-256 is one the catalog lists for it;
  anything else is deleted. Downloads use https only.
- A link captured from Microsoft's page is used only if it is an https
  address of an `.iso` file on Microsoft's download servers.
- A drive is untrusted input. The exFAT driver checks what a volume says
  about itself before acting on it, and refuses any write of its own that
  would land outside the partition it was given.
- Nothing is written to an existing exFAT volume until all of it has been
  read and found consistent: every folder's entries and checksums, every
  file's clusters in range, marked as in use, and belonging to that file
  alone, every FAT chain as long as its file. A volume that contradicts
  itself is refused with `VOLUME_DAMAGED` and the advice to repair it on a
  computer; adding, deleting and moving all stop there, having written
  nothing. (Space that is marked as used and belongs to no file, which an
  interrupted copy leaves, is let pass: it cannot lead a write astray. The
  app shows how much there is and says that a repair on a computer gives
  it back.) The examination reads every folder, which takes a while on a
  drive with many; the app shows "Checking drive" and how many folders
  have been read. Beyond 1 GiB of folders, some 8,000 on a large drive, it
  gives up and the change is refused with `TOO_MANY_FOLDERS`.
- On a multiboot drive, images are listed, added and deleted only in the
  `/BootPilot` folder. Outside it the core writes one thing, the search
  folder in `ventoy/ventoy.json`, and moves images from the top folder into
  the images folder only when the user asks for it.
- A job starts only from a plan the core has validated: the image must be a
  catalog entry or a file chosen on the phone, written in a way the catalog
  allows, and it must fit the drive. A plan cannot name a drive; one that
  tries is refused. The drive is only ever chosen by the user.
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

After changing the entries of `data/catalog.json`, write the plan schema again
with `BOOTPILOT_WRITE_SCHEMA=1 cargo test -p bootpilot_plan`; a test fails
while the two disagree.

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
