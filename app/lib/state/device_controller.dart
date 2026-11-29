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

  /// Null until the platform has answered.
  bool? hostSupported;
  List<UsbDeviceInfo> devices = const [];
  int? selectedId;
  bool checking = false;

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
      notifyListeners();
    }
  }

  /// Deletes an image from the images folder of the checked multiboot
  /// drive, then reads the drive again so the report shows what is really
  /// on it.
  Future<void> deleteImage(UsbDeviceInfo device, String name) =>
      _change(device, (fd) => core.deleteLibraryImage(usbFd: fd, name: name));

  /// Moves the images outside the images folder into it, then reads the
  /// drive again. Only called once the user has agreed to it.
  Future<void> moveImages(UsbDeviceInfo device) =>
      _change(device, (fd) => core.moveLibraryImages(usbFd: fd));

  Future<void> _change(
    UsbDeviceInfo device,
    Future<void> Function(int fd) change,
  ) async {
    if (checking) return;
    checking = true;
    failure = null;
    notifyListeners();
    try {
      final fd = await platform.openUsb(device.deviceId);
      try {
        try {
          await change(fd);
        } finally {
          // Whatever happened, show the drive as it is now.
          report = await core.probeUsb(fd);
        }
      } finally {
        await platform.closeUsb(device.deviceId);
      }
    } catch (error) {
      failure = AppFailure.from(error);
    } finally {
      checking = false;
      notifyListeners();
    }
  }

  @override
  void dispose() {
    _usbChanges?.cancel();
    super.dispose();
  }
}
