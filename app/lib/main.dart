import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'app.dart';
import 'bridge/api.dart' as bridge;
import 'bridge/frb_generated.dart';
import 'core/core_api.dart';
import 'platform/platform_bridge.dart';
import 'state/failure.dart';
import 'theme.dart';
import 'widgets/notice.dart';

Future<void> main() async {
  WidgetsFlutterBinding.ensureInitialized();
  await SystemChrome.setEnabledSystemUIMode(SystemUiMode.edgeToEdge);

  final platform = MethodChannelPlatformBridge();
  try {
    await RustLib.init();
    await bridge.initCore(stateDir: await platform.stateDir());
  } catch (error) {
    runApp(_StartupFailedApp(failure: AppFailure.from(error)));
    return;
  }
  runApp(BootPilotApp(core: const RustCoreApi(), platform: platform));
}

/// Shown when the Rust core cannot be loaded, instead of a blank screen.
class _StartupFailedApp extends StatelessWidget {
  const _StartupFailedApp({required this.failure});

  final AppFailure failure;

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: 'BootPilot',
      theme: buildTheme(Brightness.light),
      darkTheme: buildTheme(Brightness.dark),
      home: Scaffold(
        appBar: AppBar(title: const Text('BootPilot could not start')),
        body: SafeArea(
          child: Padding(
            padding: const EdgeInsets.all(16),
            child: Notice.failure(failure),
          ),
        ),
      ),
    );
  }
}
