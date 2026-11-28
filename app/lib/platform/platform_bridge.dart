import 'package:flutter/services.dart';

/// A failure reported by the Android platform layer.
class PlatformFailure implements Exception {
  const PlatformFailure({
    required this.code,
    required this.detail,
    required this.hint,
  });

  final String code;
  final String detail;
  final String hint;

  @override
  String toString() => '$code: $detail';
}

/// A USB mass-storage device as Android describes it. Capacity and
/// eligibility are not known here; they come from the core's probe.
class UsbDeviceInfo {
  const UsbDeviceInfo({
    required this.deviceId,
    required this.vendorId,
    required this.productId,
    this.manufacturer,
    this.product,
  });

  final int deviceId;
  final int vendorId;
  final int productId;
  final String? manufacturer;
  final String? product;

  String get label {
    final parts = [
      manufacturer,
      product,
    ].map((part) => part?.trim() ?? '').where((part) => part.isNotEmpty);
    return parts.isEmpty ? 'USB drive' : parts.join(' ');
  }

  String get usbId => '${_hex(vendorId)}:${_hex(productId)}';

  static String _hex(int value) => value.toRadixString(16).padLeft(4, '0');
}

class PickedImage {
  const PickedImage({required this.uri, required this.name, this.sizeBytes});

  final String uri;
  final String name;
  final int? sizeBytes;
}

/// Everything the app needs from Android itself.
abstract interface class PlatformBridge {
  /// Directory for the core's job record, excluded from backups.
  Future<String> stateDir();

  Future<bool> usbHostSupported();

  Future<List<UsbDeviceInfo>> listUsb();

  /// Asks the user for access to the device. Returns whether it was granted.
  Future<bool> requestUsb(int deviceId);

  /// Opens the device and returns its file descriptor, which stays owned by
  /// the platform until [closeUsb].
  Future<int> openUsb(int deviceId);

  Future<void> closeUsb(int deviceId);

  /// Shows the system file picker. Returns null if the user backed out.
  Future<PickedImage?> pickImage();

  /// Opens the image and returns a descriptor the core takes ownership of.
  Future<int> openImage(String uri);

  /// Starts the foreground service that keeps the current job alive and
  /// closes [deviceId] when the job ends.
  Future<void> startFlashService(int deviceId);

  Future<bool> requestNotifications();

  /// Fires whenever a USB device is attached or detached.
  Stream<void> usbChanges();
}

class MethodChannelPlatformBridge implements PlatformBridge {
  static const _methods = MethodChannel('bootpilot/platform');
  static const _usbEvents = EventChannel('bootpilot/usb_events');

  Future<T> _invoke<T>(String method, [Map<String, Object?>? arguments]) async {
    try {
      return await _methods.invokeMethod<T>(method, arguments) as T;
    } on PlatformException catch (error) {
      throw PlatformFailure(
        code: error.code,
        detail: error.message ?? 'The platform reported an error.',
        hint: error.details is String
            ? error.details as String
            : 'Try again. If it keeps failing, restart the app.',
      );
    }
  }

  @override
  Future<String> stateDir() => _invoke<String>('stateDir');

  @override
  Future<bool> usbHostSupported() => _invoke<bool>('usbHostSupported');

  @override
  Future<List<UsbDeviceInfo>> listUsb() async {
    final devices = await _invoke<List<Object?>>('listUsb');
    return [
      for (final device in devices.cast<Map<Object?, Object?>>())
        UsbDeviceInfo(
          deviceId: device['deviceId'] as int,
          vendorId: device['vendorId'] as int,
          productId: device['productId'] as int,
          manufacturer: device['manufacturer'] as String?,
          product: device['product'] as String?,
        ),
    ];
  }

  @override
  Future<bool> requestUsb(int deviceId) =>
      _invoke<bool>('requestUsb', {'deviceId': deviceId});

  @override
  Future<int> openUsb(int deviceId) =>
      _invoke<int>('openUsb', {'deviceId': deviceId});

  @override
  Future<void> closeUsb(int deviceId) =>
      _invoke<void>('closeUsb', {'deviceId': deviceId});

  @override
  Future<PickedImage?> pickImage() async {
    final picked = await _invoke<Map<Object?, Object?>?>('pickImage');
    if (picked == null) return null;
    return PickedImage(
      uri: picked['uri'] as String,
      name: picked['name'] as String,
      sizeBytes: picked['size'] as int?,
    );
  }

  @override
  Future<int> openImage(String uri) => _invoke<int>('openImage', {'uri': uri});

  @override
  Future<void> startFlashService(int deviceId) =>
      _invoke<void>('startFlashService', {'deviceId': deviceId});

  @override
  Future<bool> requestNotifications() => _invoke<bool>('requestNotifications');

  @override
  Stream<void> usbChanges() => _usbEvents.receiveBroadcastStream();
}
