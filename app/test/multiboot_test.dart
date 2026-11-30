import 'dart:async';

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
      expect(find.text('Images in the BootPilot folder'), findsWidgets);
      expect(
        find.bySemanticsLabel(
          'Images in the BootPilot folder: 12.0 GB, Other files: 0 bytes, '
          'Free: 18.7 GB',
        ),
        findsOneWidget,
      );
      expect(find.text('Images outside the folder'), findsNothing);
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
      find.text(
        'Win11.iso will be removed from the BootPilot folder of the drive. '
        'Nothing else on the drive changes.',
      ),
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

  testWidgets('images outside the folder are shown and moved only when the '
      'user agrees', (tester) async {
    core.nextReport = report(multiboot: olderLibrary);
    await pumpApp(tester);
    await chooseDrive(tester);

    // What the drive holds, and what that means, in the core's words.
    expect(find.text('No images yet.'), findsOneWidget);
    expect(find.text('Images outside the folder'), findsOneWidget);
    expect(find.text('mint.iso'), findsOneWidget);
    expect(find.text('rescue.img'), findsOneWidget);
    expect(find.text(looseNotice), findsOneWidget);
    expect(
      find.bySemanticsLabel(
        'Images in the BootPilot folder: 0 bytes, Other files: 9.1 GB, '
        'Free: 21.6 GB',
      ),
      findsOneWidget,
    );
    // An image outside the folder cannot be deleted from here.
    expect(find.byTooltip('Delete mint.iso'), findsNothing);
    expect(core.calls, isEmpty);

    final move = find.byKey(const ValueKey('move-images'));
    await tester.ensureVisible(move);
    await tester.pumpAndSettle();
    await tester.tap(move);
    await tester.pumpAndSettle();
    expect(find.text('Move into the BootPilot folder?'), findsOneWidget);
    expect(
      find.textContaining('renamed on the drive, not copied'),
      findsOneWidget,
    );
    await tester.tap(find.text('Leave them'));
    await tester.pumpAndSettle();
    expect(core.calls, isEmpty);

    await tester.tap(move);
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(FilledButton, 'Move'));
    await tester.pumpAndSettle();
    expect(core.calls, ['moveLibraryImages']);
    expect(find.text('Images outside the folder'), findsNothing);
    expect(find.byTooltip('Delete mint.iso'), findsOneWidget);
    expect(find.byTooltip('Delete rescue.img'), findsOneWidget);
    expect(
      find.bySemanticsLabel(
        'Images in the BootPilot folder: 3.7 GB, Other files: 5.4 GB, '
        'Free: 21.6 GB',
      ),
      findsOneWidget,
    );
  });

  testWidgets('a move the core refuses says why and shows the drive as it is', (
    tester,
  ) async {
    core.nextReport = report(multiboot: olderLibrary);
    core.moveError = const ApiError(
      code: 'IMAGE_EXISTS',
      detail: 'a file named "mint.iso" already exists',
      recoverable: false,
      hint:
          'Delete the image of that name from the drive\'s BootPilot folder '
          'first, or rename the file.',
    );
    await pumpApp(tester);
    await chooseDrive(tester);
    final move = find.byKey(const ValueKey('move-images'));
    await tester.ensureVisible(move);
    await tester.pumpAndSettle();
    await tester.tap(move);
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(FilledButton, 'Move'));
    await tester.pumpAndSettle();

    expect(find.text('a file named "mint.iso" already exists'), findsOneWidget);
    expect(find.text('Images outside the folder'), findsOneWidget);
  });

  testWidgets('settings on the drive that cannot be changed are named', (
    tester,
  ) async {
    const problem =
        'ventoy.json is not valid JSON: expected value at line 1 column 3. '
        'BootPilot does not overwrite a settings file it cannot keep.';
    core.nextReport = report(
      multiboot: const Library(
        folder: 'BootPilot',
        images: [],
        loose: [],
        settingsProblem: problem,
        imagesBytes: 0,
        otherBytes: 1000000,
        freeBytes: 30000000000,
        roomBytes: 30000000000,
        totalBytes: 30700000000,
        lostBytes: 0,
      ),
    );
    await pumpApp(tester);
    await chooseDrive(tester);
    expect(
      find.text('No image can be added to this drive as it is'),
      findsOneWidget,
    );
    expect(find.text(problem), findsOneWidget);
  });

  testWidgets('a drive whose file system is inconsistent says so', (
    tester,
  ) async {
    const damage =
        'the drive\'s file system is inconsistent: Photos/one.jpg has cluster '
        '9, which also belongs to something else. BootPilot writes nothing '
        'to a drive whose file system contradicts itself.';
    core.nextReport = report(
      multiboot: const Library(
        folder: 'BootPilot',
        images: [LibraryItem(name: 'ubuntu.iso', bytes: 6200000000)],
        loose: [],
        damage: damage,
        imagesBytes: 6200000000,
        otherBytes: 1000000,
        freeBytes: 24000000000,
        roomBytes: 24000000000,
        totalBytes: 30700000000,
        lostBytes: 0,
      ),
    );
    await pumpApp(tester);
    await chooseDrive(tester);
    expect(
      find.text('Nothing on this drive can be changed as it is'),
      findsOneWidget,
    );
    expect(find.text(damage), findsOneWidget);
  });

  testWidgets(
    'space that belongs to no file is shown with how to get it back',
    (tester) async {
      const notice =
          '5.0 MB of this drive is marked as used but belongs to no file. '
          'Repairing the drive on a computer gives the space back.';
      core.nextReport = report(
        multiboot: const Library(
          folder: 'BootPilot',
          images: [LibraryItem(name: 'ubuntu.iso', bytes: 6200000000)],
          loose: [],
          lostNotice: notice,
          lostBytes: 5000000,
          imagesBytes: 6200000000,
          otherBytes: 1000000,
          freeBytes: 24000000000,
          roomBytes: 24000000000,
          totalBytes: 30700000000,
        ),
      );
      await pumpApp(tester);
      await chooseDrive(tester);

      final token = find.byKey(const ValueKey('token-drive'));
      await tester.ensureVisible(token);
      await tester.pumpAndSettle();
      await tester.tap(token);
      await tester.pumpAndSettle();
      final sheet = find.byType(BottomSheet);
      for (final line in [
        'Lost, belongs to no file',
        '5.0 MB',
        'Some space on this drive is lost',
        notice,
      ]) {
        expect(
          find.descendant(of: sheet, matching: find.text(line)),
          findsOneWidget,
          reason: line,
        );
      }
      // Nothing is refused because of it.
      expect(
        find.text('Nothing on this drive can be changed as it is'),
        findsNothing,
      );
    },
  );

  testWidgets('while a drive is checked the app says so and how far it is', (
    tester,
  ) async {
    core.nextReport = report(multiboot: library);
    core.nextDriveChecks = const [
      DriveCheck(folders: 1234, message: '1,234 folders read'),
    ];
    final gate = core.checkGate = Completer<void>();
    await pumpApp(tester);

    final token = find.byKey(const ValueKey('token-drive'));
    await tester.ensureVisible(token);
    await tester.pumpAndSettle();
    await tester.tap(token);
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(ListTile, 'SanDisk Ultra'));
    // The check is under way: the spinner keeps the app from settling.
    for (var step = 0; step < 10; step++) {
      await tester.pump(const Duration(milliseconds: 100));
    }
    expect(find.text('Checking drive'), findsOneWidget);
    expect(find.text('1,234 folders read'), findsOneWidget);

    gate.complete();
    await tester.pumpAndSettle();
    expect(find.text('Checking drive'), findsNothing);
    expect(find.text('1,234 folders read'), findsNothing);

    // The same before an image is deleted: the drive is read first.
    final again = core.checkGate = Completer<void>();
    final delete = find.byTooltip('Delete ubuntu.iso');
    await tester.ensureVisible(delete);
    await tester.pumpAndSettle();
    await tester.tap(delete);
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
    for (var step = 0; step < 10; step++) {
      await tester.pump(const Duration(milliseconds: 100));
    }
    expect(find.text('Checking drive'), findsOneWidget);
    expect(find.text('1,234 folders read'), findsOneWidget);
    again.complete();
    await tester.pumpAndSettle();
    expect(find.text('Checking drive'), findsNothing);
  });

  testWidgets('a job that reads the drive first says that it is checking it', (
    tester,
  ) async {
    await pumpApp(tester);
    await startJob(tester);
    core.events.add(
      jobEvent(FlashState.checkingDrive, message: '310 folders read'),
    );
    await tester.pumpAndSettle();
    expect(find.text('CHECKING'), findsOneWidget);
    expect(find.text('Checking the drive'), findsOneWidget);
    expect(find.text('310 folders read'), findsOneWidget);
  });

  testWidgets('the drive sheet shows how the space of the drive is used', (
    tester,
  ) async {
    core.nextReport = report(multiboot: olderLibrary);
    await pumpApp(tester);
    await chooseDrive(tester);

    final token = find.byKey(const ValueKey('token-drive'));
    await tester.ensureVisible(token);
    await tester.pumpAndSettle();
    await tester.tap(token);
    await tester.pumpAndSettle();
    expect(find.text('Space on the chosen drive'), findsOneWidget);
    final sheet = find.byType(BottomSheet);
    for (final line in ['Other files', '9.1 GB', 'Free', '21.6 GB']) {
      expect(
        find.descendant(of: sheet, matching: find.text(line)),
        findsOneWidget,
      );
    }
    expect(
      find.descendant(
        of: sheet,
        matching: find.text('Images in the BootPilot folder'),
      ),
      findsOneWidget,
    );
  });

  testWidgets('setting a drive up says that it erases and that files of '
      'one\'s own are welcome afterwards', (tester) async {
    await pumpApp(tester);
    final token = find.byKey(const ValueKey('token-mode'));
    await tester.ensureVisible(token);
    await tester.pumpAndSettle();
    await tester.tap(token);
    await tester.pumpAndSettle();
    expect(
      find.textContaining('The drive is erased and set up once with Ventoy'),
      findsOneWidget,
    );
    expect(
      find.textContaining('free for your own files, copied on afterwards'),
      findsOneWidget,
    );
    await tester.tap(find.text('A multiboot drive'));
    await tester.pumpAndSettle();

    await chooseImageAndCheckDrive(tester);
    expect(
      find.textContaining(
        'Setting the drive up erases everything on it; your own files can '
        'be copied onto it afterwards.',
      ),
      findsOneWidget,
    );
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

    core.nextReport = report(multiboot: olderLibrary);
    await chooseDrive(tester);
    expect(tester.takeException(), isNull);
    expect(find.text('Images outside the folder'), findsOneWidget);
    final token = find.byKey(const ValueKey('token-drive'));
    await tester.ensureVisible(token);
    await tester.pumpAndSettle();
    await tester.tap(token);
    await tester.pumpAndSettle();
    expect(find.text('Space on the chosen drive'), findsOneWidget);
    expect(tester.takeException(), isNull);

    // The sheet is open: choosing the drive in it has the core check it
    // again, and this time it is not a multiboot drive.
    core.nextReport = report();
    final drive = find.widgetWithText(ListTile, 'SanDisk Ultra');
    await tester.ensureVisible(drive);
    await tester.pumpAndSettle();
    await tester.tap(drive);
    await tester.pumpAndSettle();
    expect(tester.takeException(), isNull);
    expect(find.text('This drive needs Ventoy 1.1.18'), findsOneWidget);
  });
}
