import 'package:bootpilot/app.dart';
import 'package:bootpilot/core/core_api.dart';
import 'package:bootpilot/platform/platform_bridge.dart';
import 'package:bootpilot/state/app_scope.dart';
import 'package:bootpilot/widgets/sentence_token.dart';
import 'package:bootpilot/widgets/usb_stick.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import 'driver.dart';
import 'fakes.dart';

void main() {
  late FakeCore core;
  late FakePlatform platform;

  setUp(() {
    core = FakeCore();
    platform = FakePlatform();
  });

  Future<void> pumpApp(WidgetTester tester) async {
    await tester.pumpWidget(BootPilotApp(core: core, platform: platform));
    await tester.pumpAndSettle();
  }

  TokenState tokenState(WidgetTester tester, String key) =>
      tester.widget<SentenceToken>(find.byKey(ValueKey(key))).state;

  testWidgets('the empty plan reads as a sentence with blanks to fill', (
    tester,
  ) async {
    final semantics = tester.ensureSemantics();
    platform.devices = [];
    await pumpApp(tester);

    expect(
      find.bySemanticsLabel(
        'Put an image on a USB drive as a single bootable drive.',
      ),
      findsOneWidget,
    );
    expect(find.bySemanticsLabel('Image: not chosen'), findsOneWidget);
    expect(find.bySemanticsLabel('USB drive: not chosen'), findsOneWidget);
    expect(find.bySemanticsLabel('USB drive: none connected'), findsOneWidget);
    expect(tokenState(tester, 'token-image'), TokenState.empty);
    expect(tokenState(tester, 'token-drive'), TokenState.empty);
    expect(tester.widget<UsbStick>(find.byType(UsbStick)).plugged, isFalse);
    semantics.dispose();
  });

  testWidgets('tokens and the stick are at least 48 dp tall to tap', (
    tester,
  ) async {
    await pumpApp(tester);
    for (final key in ['token-image', 'token-drive']) {
      expect(
        tester.getSize(find.byKey(ValueKey(key))).height,
        greaterThanOrEqualTo(48),
      );
    }
    expect(
      tester.getSize(find.byType(UsbStick)).height,
      greaterThanOrEqualTo(48),
    );
  });

  testWidgets(
    'a connected drive plugs in, and checking it writes its facts on the stick',
    (tester) async {
      final semantics = tester.ensureSemantics();
      await pumpApp(tester);
      expect(tester.widget<UsbStick>(find.byType(UsbStick)).plugged, isTrue);
      expect(
        find.bySemanticsLabel(
          'USB drive: SanDisk Ultra, connected, not checked yet',
        ),
        findsOneWidget,
      );

      // Tapping the stick is the same as tapping the drive token.
      await tester.tap(find.byType(UsbStick));
      await tester.pumpAndSettle();
      await tester.tap(find.widgetWithText(ListTile, 'SanDisk Ultra'));
      await tester.pumpAndSettle();

      expect(tokenState(tester, 'token-drive'), TokenState.accepted);
      expect(find.text('SanDisk Ultra 30.8 GB'), findsOneWidget);
      expect(find.text('30,752,636,928 bytes'), findsOneWidget);
      expect(find.text('512-byte sectors'), findsOneWidget);
      expect(find.text('removable'), findsOneWidget);
      expect(
        find.bySemanticsLabel(
          'USB drive: SanDisk Ultra, 30.8 GB, can be written',
        ),
        findsOneWidget,
      );
      semantics.dispose();
    },
  );

  testWidgets('a refused drive marks its token and the stick', (tester) async {
    core.nextReport = report(
      blockedReason: 'Drives larger than 512 GB are never written to.',
    );
    await pumpApp(tester);
    await chooseDrive(tester);

    expect(tokenState(tester, 'token-drive'), TokenState.refused);
    expect(tester.widget<UsbStick>(find.byType(UsbStick)).refused, isTrue);
    expect(find.text('not removable'), findsOneWidget);
  });

  testWidgets(
    'with no drive connected the drive sheet says so and can look again',
    (tester) async {
      platform.devices = [];
      await pumpApp(tester);
      await tester.tap(find.byKey(const ValueKey('token-drive')));
      await tester.pumpAndSettle();
      expect(find.text('No USB drive connected'), findsOneWidget);

      platform.devices = [stick];
      await tester.tap(find.text('Look again'));
      await tester.pumpAndSettle();
      expect(find.widgetWithText(ListTile, 'SanDisk Ultra'), findsOneWidget);
    },
  );

  testWidgets(
    'after a restart an interrupted flash is outlined until chosen again',
    (tester) async {
      core.interrupted = const InterruptedJob(
        jobId: 'j_1',
        imageName: 'ubuntu.iso',
        imageBytes: 6200000000,
        vendor: 'SanDisk',
        product: 'Ultra',
        capacityRounded: '30.8 GB',
        writtenBytes: 2147483648,
        error: ApiError(
          code: 'USB_DETACHED',
          detail: 'the USB device was disconnected',
          recoverable: true,
          hint: 'Reconnect the USB drive, then resume.',
        ),
      );
      await pumpApp(tester);

      expect(tokenState(tester, 'token-image'), TokenState.tentative);
      expect(tokenState(tester, 'token-drive'), TokenState.tentative);
      expect(
        find.text('2.1 GB of 6.2 GB is safely on the drive'),
        findsOneWidget,
      );
      expect(
        find.textContaining('Reconnect the USB drive, then resume.'),
        findsOneWidget,
      );
      final resume = tester.widget<FilledButton>(
        find.widgetWithText(FilledButton, 'Resume'),
      );
      expect(resume.onPressed, isNull);

      await tester.tap(find.text('Discard this flash'));
      await tester.pumpAndSettle();
      expect(core.calls, ['discardInterruptedJob']);
      expect(tokenState(tester, 'token-image'), TokenState.empty);
      expect(find.text('Continue'), findsOneWidget);
    },
  );

  testWidgets('at 200% text size on a small phone nothing overflows', (
    tester,
  ) async {
    tester.view.physicalSize = const Size(360, 640);
    tester.view.devicePixelRatio = 1;
    tester.platformDispatcher.textScaleFactorTestValue = 2;
    addTearDown(tester.view.reset);
    addTearDown(tester.platformDispatcher.clearAllTestValues);

    platform.nextImage = const PickedImage(
      uri: 'content://downloads/long',
      name: 'ubuntu-24.04.3-desktop-amd64.iso',
      sizeBytes: 6200000000,
    );
    core.nextReport = report(
      warnings: ['This drive is unusually large for a boot stick.'],
    );
    await pumpApp(tester);
    await chooseImageAndCheckDrive(tester);

    // A layout overflow is reported as an exception and fails the test.
    expect(tester.takeException(), isNull);
    expect(find.text('ubuntu-24.04.3-desktop-amd64.iso'), findsOneWidget);
  });

  testWidgets('with reduced motion the stick plugs in without animating', (
    tester,
  ) async {
    tester.platformDispatcher.accessibilityFeaturesTestValue =
        const FakeAccessibilityFeatures(disableAnimations: true);
    addTearDown(tester.platformDispatcher.clearAllTestValues);
    platform.devices = [];
    await pumpApp(tester);

    platform.devices = [stick];
    final devices = AppScope.of(tester.element(find.byType(UsbStick))).devices;
    devices.refresh();
    await tester.pump();
    await tester.pump();

    expect(tester.widget<UsbStick>(find.byType(UsbStick)).plugged, isTrue);
    expect(tester.hasRunningAnimations, isFalse);
  });
}
