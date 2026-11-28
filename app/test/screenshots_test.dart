// Renders every screen to PNG files for review.
//
//   flutter test --update-goldens test/screenshots_test.dart
//
// writes test/screenshots/*.png. Without --update-goldens the screens are
// still built, but nothing is compared: text rendering differs between
// machines, so these images are for looking at, not for regression checks.

import 'dart:io';

import 'package:bootpilot/app.dart';
import 'package:bootpilot/core/core_api.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

import 'driver.dart';
import 'fakes.dart';

/// Loads real fonts so the images show text instead of test boxes. The
/// display face is the app's own; the others come from the Flutter SDK and,
/// for monospace, from the machine if it has one.
Future<void> loadFonts() async {
  Future<void> load(String family, List<String> paths) async {
    final loader = FontLoader(family);
    var found = false;
    for (final path in paths) {
      final file = File(path);
      if (file.existsSync()) {
        loader.addFont(
          file.readAsBytes().then((bytes) => ByteData.sublistView(bytes)),
        );
        found = true;
      }
    }
    if (found) await loader.load();
  }

  final sdkFonts =
      '${Platform.environment['FLUTTER_ROOT']}/bin/cache/artifacts/material_fonts';
  await load('Bricolage', ['assets/fonts/BricolageGrotesque-Bold.ttf']);
  await load('Roboto', [
    '$sdkFonts/Roboto-Regular.ttf',
    '$sdkFonts/Roboto-Medium.ttf',
  ]);
  await load('MaterialIcons', ['$sdkFonts/MaterialIcons-Regular.otf']);
  await load('monospace', [
    '/System/Library/Fonts/SFNSMono.ttf',
    '/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf',
  ]);
}

void main() {
  setUpAll(loadFonts);

  /// Builds the app, runs [steps] and writes what is on screen to
  /// `screenshots/<name>.png`.
  void screenshot(
    String name, {
    Brightness brightness = Brightness.dark,
    FakePlatform Function()? platform,
    FakeCore Function()? core,
    Future<void> Function(WidgetTester tester, FakeCore core)? steps,
  }) {
    testWidgets(name, (tester) async {
      tester.view.physicalSize = const Size(1080, 2340);
      tester.view.devicePixelRatio = 2.625;
      tester.platformDispatcher.platformBrightnessTestValue = brightness;
      addTearDown(tester.view.reset);
      addTearDown(tester.platformDispatcher.clearAllTestValues);

      final fakeCore = core?.call() ?? FakeCore();
      await tester.pumpWidget(
        BootPilotApp(
          core: fakeCore,
          platform: platform?.call() ?? FakePlatform(),
        ),
      );
      await tester.pumpAndSettle();
      await steps?.call(tester, fakeCore);

      expect(find.byKey(const ValueKey('primary-action')), findsOneWidget);
      if (autoUpdateGoldenFiles) {
        await expectLater(
          find.byType(MaterialApp),
          matchesGoldenFile('screenshots/$name.png'),
        );
      }
    });
  }

  /// Starts a job and delivers [events] to the UI.
  Future<void> Function(WidgetTester, FakeCore) job(List<JobEvent> events) {
    return (tester, core) async {
      await startJob(tester);
      for (final event in events) {
        core.events.add(event);
        await tester.pumpAndSettle();
      }
    };
  }

  final awaiting = jobEvent(FlashState.awaitingConfirm, confirm: prompt);
  final writing = jobEvent(
    FlashState.writing,
    progress: 0.42,
    bytesDone: 2604000000,
  );
  final verifying = jobEvent(
    FlashState.verifyingWrite,
    progress: 0.6,
    bytesDone: 3720000000,
  );

  screenshot('home_empty_dark', platform: () => FakePlatform()..devices = []);
  screenshot('home_connected_dark', steps: (tester, _) => chooseImage(tester));
  for (final brightness in Brightness.values) {
    screenshot(
      'home_ready_${brightness.name}',
      brightness: brightness,
      steps: (tester, _) => chooseImageAndCheckDrive(tester),
    );
  }
  screenshot(
    'home_refused_dark',
    core: () => FakeCore()
      ..nextReport = report(
        blockedReason:
            'This drive identifies itself as a fixed disk, not a removable flash drive. '
            'Fixed disks (SSD and hard-disk enclosures) are never written to.',
      ),
    steps: (tester, _) => chooseImageAndCheckDrive(tester),
  );

  for (final brightness in Brightness.values) {
    screenshot(
      'wipe_${brightness.name}',
      brightness: brightness,
      steps: (tester, core) async {
        await job([awaiting])(tester, core);
        await tester.enterText(find.byType(TextField), '69');
        await tester.pumpAndSettle();
      },
    );
  }
  screenshot('flash_writing_dark', steps: job([awaiting, writing]));
  screenshot(
    'flash_verifying_dark',
    steps: job([awaiting, writing, verifying]),
  );
  screenshot(
    'flash_done_dark',
    steps: job([
      awaiting,
      verifying,
      jobEvent(
        FlashState.done,
        progress: 1,
        message:
            'Written and verified. SHA-256: '
            '9f2c1d6e0b7a4c53e8a1f09b6d2e47c1a3b5d7f90e1c2a4b6d8f0a1c3e5b7d9f',
      ),
    ]),
  );
  screenshot(
    'flash_failed_dark',
    steps: job([
      awaiting,
      writing,
      jobEvent(
        FlashState.failed,
        error: const ApiError(
          code: 'USB_DETACHED',
          detail: 'block 5085184: the USB device was disconnected',
          recoverable: true,
          hint: 'Reconnect the USB drive, then resume.',
        ),
      ),
    ]),
  );
}
