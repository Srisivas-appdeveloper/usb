import 'package:bootpilot/app.dart';
import 'package:bootpilot/core/core_api.dart';
import 'package:bootpilot/theme.dart';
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

  /// Starts a job and delivers [events] to the UI one after another.
  Future<void> runJob(WidgetTester tester, List<JobEvent> events) async {
    await tester.pumpWidget(BootPilotApp(core: core, platform: platform));
    await tester.pumpAndSettle();
    await startJob(tester);
    for (final event in events) {
      core.events.add(event);
      await tester.pumpAndSettle();
    }
  }

  StickVessel vessel(WidgetTester tester) =>
      tester.widget<StickVessel>(find.byType(StickVessel));

  void useSmallPhoneWithLargeText(WidgetTester tester) {
    tester.view.physicalSize = const Size(360, 640);
    tester.view.devicePixelRatio = 1;
    tester.platformDispatcher.textScaleFactorTestValue = 2;
    addTearDown(tester.view.reset);
    addTearDown(tester.platformDispatcher.clearAllTestValues);
  }

  const detached = ApiError(
    code: 'USB_DETACHED',
    detail: 'block 4096: the USB device was disconnected',
    recoverable: true,
    hint: 'Reconnect the USB drive, then resume.',
  );

  group('confirm wipe', () {
    final awaiting = jobEvent(FlashState.awaitingConfirm, confirm: prompt);

    testWidgets('the screen is in the danger palette and only there', (
      tester,
    ) async {
      await tester.pumpWidget(BootPilotApp(core: core, platform: platform));
      await tester.pumpAndSettle();
      Color background() => Theme.of(
        tester.element(find.byType(Scaffold)),
      ).scaffoldBackgroundColor;
      expect(background(), Palette.light.background);

      await startJob(tester);
      core.events.add(awaiting);
      await tester.pumpAndSettle();
      expect(background(), Palette.light.dangerBackground);
      expect(
        Theme.of(tester.element(find.byType(FilledButton))).colorScheme.primary,
        Palette.light.danger,
      );
    });

    testWidgets('the drive drains as the digits are typed', (tester) async {
      final semantics = tester.ensureSemantics();
      await runJob(tester, [awaiting]);
      expect(vessel(tester).level, 1);
      expect(
        find.bySemanticsLabel('The drive that will be erased'),
        findsOneWidget,
      );

      await tester.enterText(find.byType(TextField), '69');
      await tester.pumpAndSettle();
      expect(vessel(tester).level, 0.5);

      await tester.enterText(find.byType(TextField), '6928');
      await tester.pumpAndSettle();
      expect(vessel(tester).level, 0);
      semantics.dispose();
    });

    testWidgets('it names the drive, its exact capacity and the image', (
      tester,
    ) async {
      await runJob(tester, [awaiting]);
      expect(find.text('SanDisk'), findsOneWidget);
      expect(find.text('Ultra'), findsOneWidget);
      expect(find.text('30,752,636,928 bytes'), findsOneWidget);
      expect(find.text('ubuntu.iso'), findsOneWidget);
    });

    testWidgets('closing it cancels the job', (tester) async {
      await runJob(tester, [awaiting]);
      await tester.tap(find.byTooltip('Cancel'));
      await tester.pumpAndSettle();
      expect(core.calls.last, 'cancelJob');
    });

    testWidgets('resuming says how much is already on the drive', (
      tester,
    ) async {
      const resuming = ConfirmPrompt(
        vendor: 'SanDisk',
        product: 'Ultra',
        capacityExact: '30,752,636,928',
        capacityRounded: '30.8 GB',
        imageName: 'ubuntu.iso',
        imageBytes: 6200000000,
        warnings: ['This drive is unusually large for a boot stick.'],
        resumeFromBytes: 2147483648,
      );
      await runJob(tester, [
        jobEvent(FlashState.awaitingConfirm, confirm: resuming),
      ]);
      expect(find.textContaining('the first 2.1 GB'), findsOneWidget);
      expect(
        find.text('This drive is unusually large for a boot stick.'),
        findsOneWidget,
      );
    });

    testWidgets('at 200% text size nothing overflows', (tester) async {
      useSmallPhoneWithLargeText(tester);
      await runJob(tester, [awaiting]);
      await tester.enterText(find.byType(TextField), '1234');
      await tester.pumpAndSettle();
      await tester.tap(find.text('Erase drive and flash'));
      await tester.pumpAndSettle();
      expect(tester.takeException(), isNull);
      expect(find.textContaining('do not match'), findsOneWidget);
    });
  });

  group('flashing', () {
    final writing = jobEvent(
      FlashState.writing,
      progress: 0.42,
      bytesDone: 2604000000,
    );
    final verifying = jobEvent(
      FlashState.verifyingWrite,
      progress: 0.5,
      bytesDone: 3100000000,
    );

    testWidgets('the stick fills while writing and is swept while verifying', (
      tester,
    ) async {
      final semantics = tester.ensureSemantics();
      await runJob(tester, [
        jobEvent(FlashState.awaitingConfirm, confirm: prompt),
        writing,
      ]);
      expect(find.text('Writing ubuntu.iso to SanDisk Ultra'), findsOneWidget);
      expect((vessel(tester).level, vessel(tester).sweep), (0.42, 0));
      expect(
        find.bySemanticsLabel(
          'The drive: 42 percent written, 0 percent verified',
        ),
        findsOneWidget,
      );

      core.events.add(verifying);
      await tester.pumpAndSettle();
      expect(find.text('Checking every byte on SanDisk Ultra'), findsOneWidget);
      expect((vessel(tester).level, vessel(tester).sweep), (1, 0.5));
      expect(find.text('50%'), findsOneWidget);

      core.events.add(
        jobEvent(
          FlashState.done,
          progress: 1,
          message: 'Written and verified. SHA-256: 9f2c',
        ),
      );
      await tester.pumpAndSettle();
      expect((vessel(tester).level, vessel(tester).sweep), (1, 1));
      expect(find.text('Written and verified. SHA-256: 9f2c'), findsOneWidget);
      expect(find.text('You can unplug the drive now.'), findsOneWidget);
      semantics.dispose();
    });

    testWidgets('a failure leaves the stick where it stopped, in alarm', (
      tester,
    ) async {
      await runJob(tester, [
        writing,
        jobEvent(FlashState.failed, error: detached),
      ]);
      expect(vessel(tester).level, 0.42);
      expect(vessel(tester).alarmed, isTrue);
      expect(find.text('Error code: USB_DETACHED'), findsOneWidget);
      expect(find.textContaining('resume this flash'), findsOneWidget);
    });

    testWidgets('an image that is too large fails before anything is written', (
      tester,
    ) async {
      await runJob(tester, [
        jobEvent(
          FlashState.failed,
          error: const ApiError(
            code: 'IMAGE_TOO_LARGE',
            detail: 'the image is 64.0 GB but the drive holds only 30.8 GB',
            recoverable: false,
            hint: 'Use a larger USB drive or a smaller image.',
          ),
        ),
      ]);
      expect(vessel(tester).level, 0);
      expect(find.text('Error code: IMAGE_TOO_LARGE'), findsOneWidget);
      expect(
        find.text('the image is 64.0 GB but the drive holds only 30.8 GB'),
        findsOneWidget,
      );
      expect(
        find.text('Use a larger USB drive or a smaller image.'),
        findsOneWidget,
      );
      expect(find.textContaining('resume this flash'), findsNothing);
    });

    testWidgets('cancelling says what state the drive is in', (tester) async {
      await runJob(tester, [
        writing,
        jobEvent(
          FlashState.cancelled,
          message: 'Cancelled. The drive is partly written.',
        ),
      ]);
      expect(find.text('Flashing was cancelled'), findsOneWidget);
      expect(
        find.text('Cancelled. The drive is partly written.'),
        findsOneWidget,
      );
      expect(vessel(tester).level, 0.42);
      expect(vessel(tester).alarmed, isFalse);
    });

    testWidgets('at 200% text size nothing overflows, running or failed', (
      tester,
    ) async {
      useSmallPhoneWithLargeText(tester);
      await runJob(tester, [
        jobEvent(FlashState.awaitingConfirm, confirm: prompt),
        jobEvent(FlashState.writing, progress: 1, bytesDone: 6200000000),
      ]);
      expect(tester.takeException(), isNull);
      expect(find.text('100%'), findsOneWidget);

      core.events.add(jobEvent(FlashState.failed, error: detached));
      await tester.pumpAndSettle();
      expect(tester.takeException(), isNull);
    });
  });
}
