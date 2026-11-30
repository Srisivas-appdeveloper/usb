import 'dart:async';

import 'package:flutter/foundation.dart';

import '../core/core_api.dart';
import '../platform/platform_bridge.dart';
import 'failure.dart';

/// Tracks connected USB drives and the core's verdict on the selected one.
class DeviceController extends ChangeNotifier {
  DeviceController({required this.core, required this.platform});

  final CoreApi core;
  final PlatformBridge platform;

  StreamSubscription<void>? _usbChanges;
  StreamSubscription<DriveCheck>? _checks;

  /// Null until the platform has answered.
  bool? hostSupported;
  List<UsbDeviceInfo> devices = const [];
  int? selectedId;
  bool checking = false;

  /// How far the core has come reading the drive's folders, while it does.
  /// It reads all of them when a drive is checked and before it changes
  /// anything on one, which takes a while on a drive with many.
  DriveCheck? checkProgress;

  /// The core's report on the selected drive, once it has been checked.
  DeviceReport? report;
  AppFailure? failure;

  /// The checked drive, if it is connected and the core allows writing it.
  UsbDeviceInfo? get writableDevice {
    if (report == null || report!.blockedReason != null) return null;
    return devices.where((device) => device.deviceId == selectedId).firstOrNull;
  }

  Future<void> init() async {
    try {
      hostSupported = await platform.usbHostSupported();
    } catch (error) {
      failure = AppFailure.from(error);
    }
    _usbChanges = platform.usbChanges().listen((_) => refresh());
    _checks = core.driveCheckEvents().listen((progress) {
      if (!checking) return;
      checkProgress = progress;
      notifyListeners();
    });
    await refresh();
  }

  Future<void> refresh() async {
    try {
      devices = await platform.listUsb();
    } catch (error) {
      devices = const [];
      failure = AppFailure.from(error);
    }
    if (!devices.any((device) => device.deviceId == selectedId)) {
      selectedId = null;
      report = null;
    }
    notifyListeners();
  }

  /// Asks for access to [device] and has the core identify it.
  Future<void> check(UsbDeviceInfo device) async {
    if (checking) return;
    selectedId = device.deviceId;
    report = null;
    failure = null;
    checking = true;
    checkProgress = null;
    notifyListeners();

    try {
      if (!await platform.requestUsb(device.deviceId)) {
        throw const PlatformFailure(
          code: 'USB_PERMISSION_DENIED',
          detail: 'Access to the USB drive was not allowed.',
          hint: 'Tap "Check drive" again and choose Allow.',
        );
      }
      final fd = await platform.openUsb(device.deviceId);
      try {
        report = await core.probeUsb(fd);
      } finally {
        await platform.closeUsb(device.deviceId);
      }
    } catch (error) {
      failure = AppFailure.from(error);
    } finally {
      checking = false;
      checkProgress = null;
      notifyListeners();
    }
  }

  /// Deletes an image from the images folder of the checked multiboot
  /// drive and shows what the core then finds on it.
  Future<void> deleteImage(UsbDeviceInfo device, String name) =>
      _change(device, (fd) => core.deleteLibraryImage(usbFd: fd, name: name));

  /// Moves the images outside the images folder into it and shows what
  /// the core then finds on the drive. Only called once the user has
  /// agreed to it.
  Future<void> moveImages(UsbDeviceInfo device) =>
      _change(device, (fd) => core.moveLibraryImages(usbFd: fd));

  Future<void> _change(
    UsbDeviceInfo device,
    Future<Library> Function(int fd) change,
  ) async {
    if (checking) return;
    checking = true;
    checkProgress = null;
    failure = null;
    notifyListeners();
    try {
      final fd = await platform.openUsb(device.deviceId);
      try {
        Library? left;
        try {
          left = await change(fd);
        } finally {
          // The core answers a change with what the drive holds after it.
          // A change that failed is followed by reading the drive again:
          // whatever happened, the drive is shown as it is now.
          final before = report;
          report = left != null && before != null
              ? DeviceReport(
                  vendor: before.vendor,
                  product: before.product,
                  capacityBytes: before.capacityBytes,
                  capacityExact: before.capacityExact,
                  capacityRounded: before.capacityRounded,
                  blockSize: before.blockSize,
                  removable: before.removable,
                  blockedReason: before.blockedReason,
                  warnings: before.warnings,
                  multiboot: left,
                )
              : await core.probeUsb(fd);
        }
      } finally {
        await platform.closeUsb(device.deviceId);
      }
    } catch (error) {
      failure = AppFailure.from(error);
    } finally {
      checking = false;
      checkProgress = null;
      notifyListeners();
    }
  }

  @override
  void dispose() {
    _usbChanges?.cancel();
    _checks?.cancel();
    super.dispose();
  }
}
