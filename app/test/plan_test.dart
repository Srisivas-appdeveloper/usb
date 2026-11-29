import 'package:bootpilot/app.dart';
import 'package:bootpilot/core/core_api.dart';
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

  Future<void> tapText(WidgetTester tester, String text) async {
    await tester.ensureVisible(find.text(text));
    await tester.pumpAndSettle();
    await tester.tap(find.text(text));
    await tester.pumpAndSettle();
  }

  FilledButton primaryButton(WidgetTester tester) =>
      tester.widget<FilledButton>(
        find.descendant(
          of: find.byKey(const ValueKey('primary-action')),
          matching: find.bySubtype<FilledButton>(),
        ),
      );

  ListTile answer(WidgetTester tester, String title) =>
      tester.widget<ListTile>(find.widgetWithText(ListTile, title));

  testWidgets('three questions fill in the sentence with a catalog image', (
    tester,
  ) async {
    final semantics = tester.ensureSemantics();
    await pumpApp(tester);
    await tapText(tester, 'Help me choose');

    expect(find.bySemanticsLabel('Three questions'), findsOneWidget);
    expect(find.text('Question 1 of 3'), findsOneWidget);
    expect(find.text('What is the drive for?'), findsOneWidget);
    // The wizard does not ask about the drive, and says so.
    expect(
      find.text('You choose the drive yourself, after the questions.'),
      findsOneWidget,
    );
    expect(
      find.bySemanticsLabel(
        'Put an image on a USB drive as some kind of drive.',
      ),
      findsOneWidget,
    );

    await tapText(tester, 'Try or install Linux');
    expect(find.text('Question 2 of 3'), findsOneWidget);
    expect(find.text('Ubuntu Desktop 26.04.1 LTS'), findsOneWidget);
    expect(find.text('6.5 GB to download'), findsOneWidget);
    // Windows is not a Linux.
    expect(find.text('Windows 11 26H2'), findsNothing);

    await tapText(tester, 'Ubuntu Desktop 26.04.1 LTS');
    expect(find.text('Question 3 of 3'), findsOneWidget);
    expect(
      find.bySemanticsLabel('Image: Ubuntu Desktop 26.04.1 LTS'),
      findsOneWidget,
    );

    await tapText(tester, 'Only this');
    // Back on the home screen with the plan in the sentence.
    expect(find.bySemanticsLabel('Three questions'), findsNothing);
    expect(
      find.bySemanticsLabel(
        'Put Ubuntu Desktop 26.04.1 LTS on a USB drive as a single '
        'bootable drive.',
      ),
      findsOneWidget,
    );
    // The image is not on the phone, so the next thing is to download it.
    expect(
      find.text('Ubuntu Desktop 26.04.1 LTS is not on this phone yet'),
      findsOneWidget,
    );
    await chooseDrive(tester);
    expect(primaryButton(tester).onPressed, isNull);

    // The progress bar of a download never settles.
    await tester.ensureVisible(
      find.text('Download Ubuntu Desktop 26.04.1 LTS'),
    );
    await tester.pumpAndSettle();
    await tester.tap(find.text('Download Ubuntu Desktop 26.04.1 LTS'));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 500));
    expect(core.calls, contains('startCatalogDownload ubuntu-desktop'));
    semantics.dispose();
  });

  testWidgets('a wizard plan for an image on the phone can start at once', (
    tester,
  ) async {
    core.catalogItems = [catalogItem(downloaded: ubuntuFile), windowsItem()];
    await pumpApp(tester);
    await tapText(tester, 'Help me choose');
    await tapText(tester, 'Try or install Linux');
    expect(find.text('6.5 GB, on this phone'), findsOneWidget);
    await tapText(tester, 'Ubuntu Desktop 26.04.1 LTS');
    await tapText(tester, 'Several, to choose from');

    expect(find.textContaining('is not on this phone yet'), findsNothing);
    await chooseDrive(tester);
    // The drive is not a multiboot drive yet and Ventoy is not on the
    // phone, so that is asked for before anything can start.
    expect(primaryButton(tester).onPressed, isNull);
    expect(find.text('This drive needs Ventoy 1.1.18'), findsOneWidget);
  });

  testWidgets('the wizard only offers what the catalog allows for Windows', (
    tester,
  ) async {
    await pumpApp(tester);
    await tapText(tester, 'Help me choose');
    await tapText(tester, 'Install Windows');
    expect(find.text('size depends on the language'), findsOneWidget);
    await tapText(tester, 'Windows 11 26H2');

    expect(answer(tester, 'Only this').enabled, isFalse);
    expect(
      find.textContaining('only starts from a multiboot drive'),
      findsOneWidget,
    );
    // Tapping the closed answer does nothing.
    await tester.tap(find.text('Only this'));
    await tester.pumpAndSettle();
    expect(find.text('Question 3 of 3'), findsOneWidget);

    await tapText(tester, 'Several, to choose from');
    expect(
      find.bySemanticsLabel('Kind of drive: a multiboot drive'),
      findsOneWidget,
    );
    expect(find.text('Get Windows 11 26H2 from Microsoft'), findsOneWidget);
  });

  testWidgets('the wizard takes a file of your own and steps back', (
    tester,
  ) async {
    await pumpApp(tester);
    await tapText(tester, 'Help me choose');
    await tapText(tester, 'Write an image I already have');
    expect(find.text('Which file?'), findsOneWidget);

    // Back returns to the question before, not out of the wizard.
    await tester.tap(find.byTooltip('Back'));
    await tester.pumpAndSettle();
    expect(find.text('What is the drive for?'), findsOneWidget);

    await tapText(tester, 'Write an image I already have');
    await tapText(tester, 'Choose the file');
    expect(find.text('Question 3 of 3'), findsOneWidget);
    expect(find.bySemanticsLabel('Image: ubuntu.iso'), findsOneWidget);
    // Tapping the image in the sentence goes back to its question.
    await tester.tap(find.byKey(const ValueKey('token-image')));
    await tester.pumpAndSettle();
    expect(find.text('Which file?'), findsOneWidget);
    await tapText(tester, 'Choose the file');
    await tapText(tester, 'Only this');

    await chooseDrive(tester);
    await tester.tap(find.text('Continue'));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 100));
    expect(core.calls, [
      'startPlan own_file raw usb=41 file=ubuntu.iso ventoyFile=false',
    ]);
    expect(platform.calls, contains('openImage ${image.uri}'));
  });

  testWidgets('leaving the wizard changes nothing', (tester) async {
    await pumpApp(tester);
    await tapText(tester, 'Help me choose');
    await tapText(tester, 'Try or install Linux');
    await tester.tap(find.byTooltip('Back'));
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('Back'));
    await tester.pumpAndSettle();
    expect(find.bySemanticsLabel('Image: not chosen'), findsOneWidget);
  });

  testWidgets('the home screen shows what the core says about the plan', (
    tester,
  ) async {
    core.planWarnings = ['This is a multiboot drive holding 2 images.'];
    core.nextReport = report(multiboot: library);
    await pumpApp(tester);
    // Without an image there is no plan to speak of.
    expect(find.byKey(const ValueKey('plan-summary')), findsNothing);

    await chooseImageAndCheckDrive(tester);
    expect(
      find.text('SanDisk Ultra 30.8 GB will be erased for ubuntu.iso.'),
      findsOneWidget,
    );
    expect(
      find.text('This is a multiboot drive holding 2 images.'),
      findsOneWidget,
    );
    // The plan was checked against the drive as the core reported it.
    final drive = core.lastPlanContext!.drive!;
    expect(drive.name, 'SanDisk Ultra 30.8 GB');
    expect(drive.capacityBytes, 30752636928);
    expect(drive.multibootImages, 2);
    expect(drive.multibootLooseImages, 0);
    expect(drive.multibootRoomBytes, 18700000000);
    expect(drive.multibootUnmanaged, isFalse);
    expect(core.lastPlanContext!.ownFileName, 'ubuntu.iso');
    expect(core.lastPlanContext!.ownFileBytes, 6200000000);
  });

  testWidgets('a plan the core refuses cannot be started', (tester) async {
    core.planProblem = const ApiError(
      code: 'IMAGE_TOO_LARGE',
      detail: 'ubuntu.iso is 6.2 GB but the drive holds only 4.0 GB',
      recoverable: false,
      hint: 'Use a larger USB drive or a smaller image.',
    );
    await pumpApp(tester);
    await chooseImageAndCheckDrive(tester);

    expect(
      find.text('ubuntu.iso is 6.2 GB but the drive holds only 4.0 GB'),
      findsOneWidget,
    );
    expect(
      find.text('Use a larger USB drive or a smaller image.'),
      findsOneWidget,
    );
    expect(primaryButton(tester).onPressed, isNull);

    // Once the core accepts the plan, it can go on.
    core.planProblem = null;
    final token = find.byKey(const ValueKey('token-mode'));
    await tester.ensureVisible(token);
    await tester.pumpAndSettle();
    await tester.tap(token);
    await tester.pumpAndSettle();
    await tapText(tester, 'A multiboot drive');
    expect(find.textContaining('holds only'), findsNothing);
  });

  testWidgets('a finished drive comes with the steps to start from it', (
    tester,
  ) async {
    await pumpApp(tester);
    await chooseImageAndCheckDrive(tester);
    await tester.tap(find.text('Continue'));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 100));
    core.events.add(
      jobEvent(FlashState.done, progress: 1, message: 'SHA-256 abc'),
    );
    await tester.pumpAndSettle();

    expect(find.text('Starting a computer from it'), findsOneWidget);
    for (final step in FakeCore.nextSteps) {
      expect(find.text(step), findsOneWidget);
    }

    await tapText(tester, 'Find the boot key of a laptop');
    expect(find.bySemanticsLabel('Laptop boot keys'), findsWidgets);
    expect(find.text('Lenovo ThinkPad'), findsOneWidget);
  });

  testWidgets('the laptop advisor searches the list and names its sources', (
    tester,
  ) async {
    await pumpApp(tester);
    await tester.tap(find.byTooltip('Laptop boot keys'));
    await tester.pumpAndSettle();

    // Everything is listed until something is typed.
    expect(find.text('Lenovo ThinkPad'), findsOneWidget);
    expect(find.text('ASUS laptops'), findsOneWidget);
    expect(find.text('F12 when the logo screen is shown.'), findsOneWidget);
    expect(find.text('https://download.lenovo.com/guide.pdf'), findsOneWidget);
    // A field the maker's pages do not cover is left out, not filled in.
    expect(find.text('Secure Boot'), findsNothing);
    expect(find.text('TPM, for Windows 11'), findsOneWidget);

    await tester.enterText(find.byType(TextField), 'asus');
    await tester.pumpAndSettle();
    expect(core.calls.last, 'advisorSearch asus');
    expect(find.text('Lenovo ThinkPad'), findsNothing);
    expect(find.text('ASUS laptops'), findsOneWidget);
    expect(find.text('Firmware settings'), findsNothing);

    await tester.enterText(find.byType(TextField), 'toaster');
    await tester.pumpAndSettle();
    expect(find.text('Nothing in the list matches "toaster"'), findsOneWidget);

    await tester.tap(find.byTooltip('Back'));
    await tester.pumpAndSettle();
    expect(find.bySemanticsLabel('BootPilot'), findsOneWidget);
  });

  testWidgets('at 200% text size the wizard and the advisor do not overflow', (
    tester,
  ) async {
    tester.view.physicalSize = const Size(360, 640);
    tester.view.devicePixelRatio = 1;
    tester.platformDispatcher.textScaleFactorTestValue = 2;
    addTearDown(tester.view.reset);
    addTearDown(tester.platformDispatcher.clearAllTestValues);

    await pumpApp(tester);
    await tapText(tester, 'Help me choose');
    await tapText(tester, 'Install Windows');
    await tapText(tester, 'Windows 11 26H2');
    await tapText(tester, 'Several, to choose from');
    expect(tester.takeException(), isNull);
    await chooseDrive(tester);
    expect(tester.takeException(), isNull);

    await tester.tap(find.byTooltip('Laptop boot keys'));
    await tester.pumpAndSettle();
    expect(tester.takeException(), isNull);
  });
}
