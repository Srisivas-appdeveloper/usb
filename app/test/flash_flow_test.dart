import 'package:bootpilot/app.dart';
import 'package:bootpilot/core/core_api.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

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

  /// Lets pending work and the screen transition finish. Used where a
  /// progress animation is on screen, which never settles.
  Future<void> pumpBriefly(WidgetTester tester) async {
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 300));
  }

  FilledButton primaryButton(WidgetTester tester) =>
      tester.widget<FilledButton>(
        find.descendant(
          of: find.byKey(const ValueKey('primary-action')),
          matching: find.bySubtype<FilledButton>(),
        ),
      );

  Future<void> chooseImageAndCheckDrive(WidgetTester tester) async {
    await tester.tap(find.text('Browse'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Check drive'));
    await tester.pumpAndSettle();
  }

  testWidgets('a phone without USB host support says so and cannot continue', (
    tester,
  ) async {
    platform.hostSupported = false;
    platform.devices = [];
    await pumpApp(tester);

    expect(find.text('This phone cannot write USB drives'), findsOneWidget);
    expect(primaryButton(tester).onPressed, isNull);
  });

  testWidgets('a drive the core blocks shows its reason and cannot be chosen', (
    tester,
  ) async {
    core.nextReport = report(
      blockedReason: 'This drive identifies itself as a fixed disk.',
    );
    await pumpApp(tester);
    await chooseImageAndCheckDrive(tester);

    expect(
      find.text('This drive identifies itself as a fixed disk.'),
      findsOneWidget,
    );
    expect(find.text('30,752,636,928 bytes', findRichText: true), findsNothing);
    expect(find.textContaining('30,752,636,928 bytes'), findsOneWidget);
    expect(primaryButton(tester).onPressed, isNull);
    expect(platform.calls, ['openUsb 1002', 'closeUsb 1002']);
  });

  testWidgets('refusing USB access is reported with a way forward', (
    tester,
  ) async {
    platform.grantUsb = false;
    await pumpApp(tester);
    await tester.tap(find.text('Check drive'));
    await tester.pumpAndSettle();

    expect(
      find.text('Access to the USB drive was not allowed.'),
      findsOneWidget,
    );
    expect(platform.calls, isEmpty);
  });

  testWidgets(
    'nothing can start until an image is chosen and the drive is checked',
    (tester) async {
      await pumpApp(tester);
      expect(primaryButton(tester).onPressed, isNull);

      await tester.tap(find.text('Browse'));
      await tester.pumpAndSettle();
      expect(find.text('ubuntu.iso'), findsOneWidget);
      expect(primaryButton(tester).onPressed, isNull);

      await tester.tap(find.text('Check drive'));
      await tester.pumpAndSettle();
      expect(primaryButton(tester).onPressed, isNotNull);
    },
  );

  testWidgets('flashing goes through confirmation, progress and result', (
    tester,
  ) async {
    core.nextReport = report(warnings: ['This drive is unusually large.']);
    await pumpApp(tester);
    await chooseImageAndCheckDrive(tester);
    expect(find.text('This drive is unusually large.'), findsOneWidget);

    await tester.tap(find.text('Continue'));
    await pumpBriefly(tester);
    expect(core.calls, ['startRawFlash 41 42 ubuntu.iso']);
    expect(platform.calls.last, 'startFlashService 1002');

    core.events.add(jobEvent(FlashState.awaitingConfirm, confirm: prompt));
    await tester.pumpAndSettle();
    expect(
      find.text('Everything on this drive will be erased'),
      findsOneWidget,
    );
    expect(find.textContaining('30,752,636,928 bytes'), findsOneWidget);
    expect(primaryButton(tester).onPressed, isNull);

    await tester.enterText(find.byType(TextField), '1234');
    await tester.pumpAndSettle();
    await tester.tap(find.text('Erase drive and flash'));
    await tester.pumpAndSettle();
    expect(find.textContaining('do not match'), findsOneWidget);
    expect(
      find.text('Everything on this drive will be erased'),
      findsOneWidget,
    );

    await tester.enterText(find.byType(TextField), '6928');
    await tester.pumpAndSettle();
    await tester.tap(find.text('Erase drive and flash'));
    await tester.pumpAndSettle();
    expect(core.calls.last, 'confirmWipe 6928');

    core.events.add(
      jobEvent(FlashState.writing, progress: 0.42, bytesDone: 2604000000),
    );
    await pumpBriefly(tester);
    expect(find.text('42%'), findsOneWidget);
    expect(find.text('2.6 GB of 6.2 GB'), findsOneWidget);
    expect(find.text('25.0 MB/s · about 2 min left'), findsOneWidget);

    core.events.add(
      jobEvent(FlashState.done, progress: 1, message: 'Written and verified.'),
    );
    await tester.pumpAndSettle();
    expect(find.text('The drive is ready'), findsOneWidget);
    expect(find.text('Written and verified.'), findsOneWidget);

    await tester.tap(find.text('Done'));
    await tester.pumpAndSettle();
    expect(find.text('Continue'), findsOneWidget);
  });

  testWidgets('a recoverable failure explains itself and offers to resume', (
    tester,
  ) async {
    await pumpApp(tester);
    await chooseImageAndCheckDrive(tester);
    await tester.tap(find.text('Continue'));
    await pumpBriefly(tester);

    core.interrupted = const InterruptedJob(
      jobId: 'j_1',
      imageName: 'ubuntu.iso',
      imageBytes: 6200000000,
      vendor: 'SanDisk',
      product: 'Ultra',
      capacityRounded: '30.8 GB',
      writtenBytes: 2147483648,
      error: null,
    );
    core.events.add(
      jobEvent(
        FlashState.failed,
        error: const ApiError(
          code: 'USB_DETACHED',
          detail: 'block 4096: the USB device was disconnected',
          recoverable: true,
          hint: 'Reconnect the USB drive, then resume.',
        ),
      ),
    );
    await tester.pumpAndSettle();
    expect(
      find.text('block 4096: the USB device was disconnected'),
      findsOneWidget,
    );
    expect(find.text('Reconnect the USB drive, then resume.'), findsOneWidget);
    expect(find.text('Error code: USB_DETACHED'), findsOneWidget);

    await tester.tap(find.text('Back to start'));
    await tester.pumpAndSettle();
    expect(find.text('A flash was interrupted'), findsOneWidget);
    expect(find.textContaining('2.1 GB of 6.2 GB'), findsOneWidget);

    await tester.tap(find.text('Resume flash'));
    await pumpBriefly(tester);
    expect(core.calls.last, 'resumeFlash 41 42');
    expect(find.text('Flashing'), findsOneWidget);
  });

  testWidgets('a job still running when the UI restarts is picked up again', (
    tester,
  ) async {
    core.latest = jobEvent(FlashState.writing, progress: 0.1);
    await pumpApp(tester);
    expect(find.text('Flashing'), findsOneWidget);

    await tester.tap(find.text('Cancel'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Stop'));
    await tester.pumpAndSettle();
    expect(core.calls, ['cancelJob']);
  });
}
