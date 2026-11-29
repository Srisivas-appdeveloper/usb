import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'core/core_api.dart';
import 'platform/platform_bridge.dart';
import 'screens/root_screen.dart';
import 'state/app_scope.dart';
import 'state/device_controller.dart';
import 'state/download_controller.dart';
import 'state/flash_controller.dart';
import 'state/plan_controller.dart';
import 'theme.dart';

class BootPilotApp extends StatefulWidget {
  const BootPilotApp({super.key, required this.core, required this.platform});

  final CoreApi core;
  final PlatformBridge platform;

  @override
  State<BootPilotApp> createState() => _BootPilotAppState();
}

class _BootPilotAppState extends State<BootPilotApp> {
  late final DeviceController _devices = DeviceController(
    core: widget.core,
    platform: widget.platform,
  );
  late final FlashController _flash = FlashController(
    core: widget.core,
    platform: widget.platform,
  );

  late final DownloadController _downloads = DownloadController(
    core: widget.core,
    platform: widget.platform,
  );

  late final PlanController _plan = PlanController(
    core: widget.core,
    flash: _flash,
    devices: _devices,
    downloads: _downloads,
  );

  @override
  void initState() {
    super.initState();
    _devices.init();
    _flash.init();
    _downloads.init();
  }

  @override
  void dispose() {
    _plan.dispose();
    _devices.dispose();
    _flash.dispose();
    _downloads.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return AppScope(
      devices: _devices,
      flash: _flash,
      downloads: _downloads,
      plan: _plan,
      child: MaterialApp(
        title: 'BootPilot',
        debugShowCheckedModeBanner: false,
        theme: buildTheme(Brightness.light),
        darkTheme: buildTheme(Brightness.dark),
        home: const RootScreen(),
        builder: (context, child) {
          // Edge to edge: the app draws behind transparent system bars and
          // each screen pads its own content.
          final dark = Theme.of(context).brightness == Brightness.dark;
          final icons = dark ? Brightness.light : Brightness.dark;
          return AnnotatedRegion<SystemUiOverlayStyle>(
            value: SystemUiOverlayStyle(
              statusBarColor: Colors.transparent,
              statusBarIconBrightness: icons,
              systemNavigationBarColor: Colors.transparent,
              systemNavigationBarIconBrightness: icons,
              systemNavigationBarContrastEnforced: false,
            ),
            child: child!,
          );
        },
      ),
    );
  }
}
