import 'package:bootpilot/app.dart';
import 'package:bootpilot/core/core_api.dart';
import 'package:bootpilot/platform/platform_bridge.dart';
import 'package:bootpilot/widgets/sentence_token.dart';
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

  Future<void> chooseMultiboot(WidgetTester tester) async {
    final token = find.byKey(const ValueKey('token-mode'));
    await tester.ensureVisible(token);
    await tester.pumpAndSettle();
    await tester.tap(token);
    await tester.pumpAndSettle();
    await tester.ensureVisible(find.text('A multiboot drive'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('A multiboot drive'));
    await tester.pumpAndSettle();
  }

  FilledButton primaryButton(WidgetTester tester) =>
      tester.widget<FilledButton>(
        find.descendant(
          of: find.byKey(const ValueKey('primary-action')),
          matching: find.bySubtype<FilledButton>(),
        ),
      );

  Future<void> tapPrimary(WidgetTester tester) async {
    await tester.tap(
      find.descendant(
        of: find.byKey(const ValueKey('primary-action')),
        matching: find.bySubtype<FilledButton>(),
      ),
    );
    await tester.pumpAndSettle();
  }

  testWidgets(
    'the kind of drive is a part of the sentence that can be changed',
    (tester) async {
      final semantics = tester.ensureSemantics();
      await pumpApp(tester);
      expect(
        find.bySemanticsLabel('Kind of drive: a single bootable drive'),
        findsOneWidget,
      );

      await chooseMultiboot(tester);
      expect(
        find.bySemanticsLabel(RegExp(r'as a multiboot drive\.$')),
        findsOneWidget,
      );
      expect(
        tester
            .widget<SentenceToken>(find.byKey(const ValueKey('token-mode')))
            .label,
        'a multiboot drive',
      );
      semantics.dispose();
    },
  );

  testWidgets('a drive that is not multiboot yet needs the Ventoy file first', (
    tester,
  ) async {
    await pumpApp(tester);
    await chooseMultiboot(tester);
    await chooseImageAndCheckDrive(tester);

    expect(find.text('This drive needs Ventoy 1.1.18'), findsOneWidget);
    expect(find.text('ventoy-1.1.18-linux.tar.gz'), findsOneWidget);
    expect(primaryButton(tester).onPressed, isNull);

    platform.nextImage = ventoyArchive;
    await tester.ensureVisible(find.text('Choose the Ventoy file'));
    await tester.tap(find.text('Choose the Ventoy file'));
    await tester.pumpAndSettle();
    expect(find.text('Chosen: ventoy-1.1.18-linux.tar.gz'), findsOneWidget);

    await tapPrimary(tester);
    expect(core.calls, [
      'startPlan own_file multiboot usb=41 file=ubuntu.iso ventoyFile=true',
    ]);
    expect(platform.calls, [
      'openUsb 1002',
      'closeUsb 1002',
      'openUsb 1002',
      'openImage content://downloads/ubuntu.iso',
      'openImage content://downloads/ventoy',
      'startFlashService 1002',
    ]);

    // Setting up erases the drive, so it goes through the wipe screen.
    core.events.add(
      jobEvent(
        FlashState.awaitingConfirm,
        confirm: const ConfirmPrompt(
          vendor: 'SanDisk',
          product: 'Ultra',
          capacityExact: '30,752,636,928',
          capacityRounded: '30.8 GB',
          imageName: 'Ventoy 1.1.18 and ubuntu.iso',
          imageBytes: 6200000000,
          warnings: [],
          resumeFromBytes: 0,
        ),
      ),
    );
    await tester.pumpAndSettle();
    expect(
      find.text('Everything on this drive will be erased'),
      findsOneWidget,
    );
    expect(find.text('Ventoy 1.1.18 and ubuntu.iso'), findsOneWidget);
  });

  testWidgets(
    'a multiboot drive lists its images and takes another without a wipe',
    (tester) async {
      core.nextReport = report(multiboot: library);
      platform.nextImage = const PickedImage(
        uri: 'content://downloads/mint.iso',
        name: 'mint.iso',
        sizeBytes: 2900000000,
      );
      await pumpApp(tester);
      await chooseMultiboot(tester);
      await chooseImageAndCheckDrive(tester);

      expect(find.text('This drive needs Ventoy 1.1.18'), findsNothing);
      expect(find.text('On this drive'), findsOneWidget);
      expect(find.text('18.7 GB free of 30.7 GB'), findsOneWidget);
      expect(find.text('ubuntu.iso'), findsOneWidget);
      expect(find.text('Win11.iso'), findsOneWidget);
      expect(
        find.text('A multiboot drive. Adding an image erases nothing.'),
        findsOneWidget,
      );
      expect(find.text('Add to drive'), findsOneWidget);

      await tapPrimary(tester);
      expect(core.calls, [
        'startPlan own_file multiboot usb=41 file=mint.iso ventoyFile=false',
      ]);
    },
  );

  testWidgets('deleting an image asks first, then shows what is left', (
    tester,
  ) async {
    core.nextReport = report(multiboot: library);
    await pumpApp(tester);
    await chooseDrive(tester);

    final delete = find.byTooltip('Delete Win11.iso');
    await tester.ensureVisible(delete);
    await tester.pumpAndSettle();
    await tester.tap(delete);
    await tester.pumpAndSettle();
    expect(
      find.text('Win11.iso will be removed from the drive.'),
      findsOneWidget,
    );

    await tester.tap(find.text('Keep'));
    await tester.pumpAndSettle();
    expect(core.calls, isEmpty);

    await tester.tap(delete);
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
    await tester.pumpAndSettle();
    expect(core.calls, ['deleteLibraryImage Win11.iso']);
    expect(find.text('Win11.iso'), findsNothing);
    expect(find.text('ubuntu.iso'), findsOneWidget);
  });

  testWidgets('a multiboot drive whose images cannot be read says so', (
    tester,
  ) async {
    core.nextReport = report(
      libraryProblem:
          "the exFAT volume is damaged: the boot region's checksum is wrong",
    );
    await pumpApp(tester);
    await chooseDrive(tester);

    expect(
      find.text('The images on this multiboot drive cannot be read'),
      findsOneWidget,
    );
    expect(find.textContaining('would erase it'), findsOneWidget);
    expect(find.text('On this drive'), findsNothing);
  });

  testWidgets(
    'a Ventoy drive made elsewhere in GPT style is not supported yet, and '
    'is only erased through the wipe screen',
    (tester) async {
      core.nextReport = report(
        multibootUnsupported:
            'This drive was set up by Ventoy elsewhere in GPT style. That is '
            'not supported yet: its images cannot be listed, added to or '
            'deleted here.',
      );
      await pumpApp(tester);
      await chooseMultiboot(tester);
      await chooseImageAndCheckDrive(tester);

      expect(find.text('Not supported yet'), findsOneWidget);
      expect(
        find.textContaining('would erase every image on it'),
        findsOneWidget,
      );
      // It is not offered as a drive to add to, nor as an empty one.
      expect(find.text('On this drive'), findsNothing);
      expect(find.text('Add to drive'), findsNothing);
      expect(find.text('This drive needs Ventoy 1.1.18'), findsNothing);
      expect(
        find.text('Starting this drive over needs Ventoy 1.1.18'),
        findsOneWidget,
      );
      expect(
        find.textContaining('Setting it up again erases every image on it'),
        findsOneWidget,
      );
      // Nothing can start until the user has fetched and chosen the file.
      expect(primaryButton(tester).onPressed, isNull);
      expect(core.calls, isEmpty);

      platform.nextImage = ventoyArchive;
      await tester.ensureVisible(find.text('Choose the Ventoy file'));
      await tester.tap(find.text('Choose the Ventoy file'));
      await tester.pumpAndSettle();
      await tapPrimary(tester);
      // A setup job: the core holds it at the wipe confirmation.
      expect(core.calls, [
        'startPlan own_file multiboot usb=41 file=ubuntu.iso ventoyFile=true',
      ]);
    },
  );

  testWidgets('the steps of setting a drive up are named as they happen', (
    tester,
  ) async {
    await pumpApp(tester);
    await startJob(tester);

    for (final (state, headline) in [
      (FlashState.verifyingDownload, 'Checking the Ventoy file'),
      (FlashState.partitioning, 'Preparing the drive'),
      (FlashState.formatting, 'Formatting the drive'),
    ]) {
      core.events.add(jobEvent(state));
      await tester.pumpAndSettle();
      expect(find.text(headline), findsOneWidget);
      expect(find.text('SETTING UP'), findsOneWidget);
    }
  });

  testWidgets('at 200% text size the library does not overflow', (
    tester,
  ) async {
    tester.view.physicalSize = const Size(360, 640);
    tester.view.devicePixelRatio = 1;
    tester.platformDispatcher.textScaleFactorTestValue = 2;
    addTearDown(tester.view.reset);
    addTearDown(tester.platformDispatcher.clearAllTestValues);

    core.nextReport = report(multiboot: library);
    await pumpApp(tester);
    await chooseMultiboot(tester);
    await chooseImageAndCheckDrive(tester);
    expect(tester.takeException(), isNull);

    core.nextReport = report();
    await chooseDrive(tester);
    expect(tester.takeException(), isNull);
    expect(find.text('This drive needs Ventoy 1.1.18'), findsOneWidget);
  });
}
