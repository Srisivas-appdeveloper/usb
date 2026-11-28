import 'package:flutter/widgets.dart';

import 'device_controller.dart';
import 'download_controller.dart';
import 'flash_controller.dart';

/// Makes the app's controllers available to every screen.
class AppScope extends InheritedWidget {
  const AppScope({
    super.key,
    required this.devices,
    required this.flash,
    required this.downloads,
    required super.child,
  });

  final DeviceController devices;
  final FlashController flash;
  final DownloadController downloads;

  static AppScope of(BuildContext context) =>
      context.dependOnInheritedWidgetOfExactType<AppScope>()!;

  @override
  bool updateShouldNotify(AppScope oldWidget) =>
      devices != oldWidget.devices ||
      flash != oldWidget.flash ||
      downloads != oldWidget.downloads;
}
