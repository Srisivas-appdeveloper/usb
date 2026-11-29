import 'package:bootpilot/app.dart';
import 'package:bootpilot/core/core_api.dart';
import 'package:bootpilot/platform/platform_bridge.dart';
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

  /// Lets transitions finish. A download that has not reported yet shows
  /// a progress bar that never stops moving, so this does not wait for
  /// every animation to end.
  Future<void> settle(WidgetTester tester) async {
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 500));
    await tester.pump(const Duration(milliseconds: 500));
  }

  Future<void> tapText(WidgetTester tester, String text) async {
    await tester.ensureVisible(find.text(text));
    await settle(tester);
    await tester.tap(find.text(text));
    await settle(tester);
  }

  Future<void> openCatalog(WidgetTester tester) async {
    final token = find.byKey(const ValueKey('token-image'));
    await tester.ensureVisible(token);
    await tester.pumpAndSettle();
    await tester.tap(token);
    await tester.pumpAndSettle();
    await tapText(tester, 'Download an image');
  }

  FilledButton primaryButton(WidgetTester tester) =>
      tester.widget<FilledButton>(
        find.descendant(
          of: find.byKey(const ValueKey('primary-action')),
          matching: find.bySubtype<FilledButton>(),
        ),
      );

  Future<void> chooseMultiboot(WidgetTester tester) async {
    final token = find.byKey(const ValueKey('token-mode'));
    await tester.ensureVisible(token);
    await tester.pumpAndSettle();
    await tester.tap(token);
    await tester.pumpAndSettle();
    await tapText(tester, 'A multiboot drive');
  }

  testWidgets('the catalog lists what can be downloaded, by kind', (
    tester,
  ) async {
    final semantics = tester.ensureSemantics();
    await pumpApp(tester);
    await openCatalog(tester);

    expect(find.bySemanticsLabel('Catalog'), findsOneWidget);
    expect(find.text('Linux'), findsOneWidget);
    expect(find.text('Windows'), findsOneWidget);
    expect(find.text('Ubuntu Desktop 26.04.1 LTS'), findsOneWidget);
    expect(find.text('6.5 GB'), findsOneWidget);
    expect(find.text('Windows 11 26H2'), findsOneWidget);
    expect(find.text('size depends on the language'), findsOneWidget);
    expect(find.textContaining('Only on a multiboot drive.'), findsOneWidget);
    // Each button says what it acts on.
    expect(
      find.bySemanticsLabel('Download Ubuntu Desktop 26.04.1 LTS'),
      findsOneWidget,
    );
    expect(
      find.bySemanticsLabel('Get Windows 11 26H2 from Microsoft'),
      findsOneWidget,
    );
    semantics.dispose();
  });

  testWidgets('one tap downloads an image, which is then used for the plan', (
    tester,
  ) async {
    await pumpApp(tester);
    await openCatalog(tester);
    await tapText(tester, 'Download');

    expect(core.calls, ['startCatalogDownload ubuntu-desktop']);
    expect(platform.calls, ['startDownloadKeeper 6482409472']);
    // While it runs nothing else can be started.
    expect(
      tester
          .widget<FilledButton>(
            find.widgetWithText(FilledButton, 'Get from Microsoft'),
          )
          .onPressed,
      isNull,
    );

    core.downloads.add(
      downloadEvent(DownloadState.downloading, bytesDone: 1296481894),
    );
    await tester.pump();
    expect(find.text('Downloading Ubuntu Desktop 26.04.1 LTS'), findsOneWidget);
    expect(
      find.text('1.3 GB of 6.5 GB · 12.0 MB/s · about 5 min left'),
      findsOneWidget,
    );

    core.downloads.add(
      downloadEvent(DownloadState.verifying, bytesDone: 3241204736),
    );
    await tester.pump();
    expect(find.text('Checking Ubuntu Desktop 26.04.1 LTS'), findsOneWidget);

    core.catalogItems = [catalogItem(downloaded: ubuntuFile), windowsItem()];
    core.downloads.add(
      downloadEvent(
        DownloadState.done,
        bytesDone: 6482409472,
        message: 'Downloaded and verified. SHA-256: 601e30fb',
        file: ubuntuFile,
      ),
    );
    await settle(tester);
    expect(
      find.text('Ubuntu Desktop 26.04.1 LTS is downloaded and verified'),
      findsOneWidget,
    );
    expect(find.text('6.5 GB, on this phone'), findsOneWidget);

    await tapText(tester, 'Use');
    // Back on the plan, with the download as its image.
    expect(find.bySemanticsLabel('Catalog'), findsNothing);
    expect(
      find.bySemanticsLabel('Image: Ubuntu Desktop 26.04.1 LTS'),
      findsOneWidget,
    );
    await chooseDrive(tester);
    await tester.tap(
      find.descendant(
        of: find.byKey(const ValueKey('primary-action')),
        matching: find.bySubtype<FilledButton>(),
      ),
    );
    await settle(tester);
    // The core opens a catalog image itself: no file is handed over.
    expect(
      platform.calls.where((call) => call.startsWith('openImage')),
      isEmpty,
    );
    expect(
      core.calls.last,
      'startPlan ubuntu-desktop raw usb=41 file=- ventoyFile=false',
    );
  });

  testWidgets('a download that fails says why and can be continued', (
    tester,
  ) async {
    await pumpApp(tester);
    await openCatalog(tester);
    await tapText(tester, 'Download');

    core.catalogItems = [catalogItem(partialBytes: 2000000000), windowsItem()];
    core.downloads.add(
      downloadEvent(
        DownloadState.failed,
        error: const ApiError(
          code: 'DOWNLOAD_NETWORK',
          detail: 'releases.ubuntu.com closed the connection early',
          recoverable: true,
          hint:
              'Check the internet connection, then start the download again. '
              'It continues where it stopped.',
        ),
      ),
    );
    await settle(tester);

    expect(
      find.text('Ubuntu Desktop 26.04.1 LTS was not downloaded'),
      findsOneWidget,
    );
    expect(find.textContaining('closed the connection early'), findsOneWidget);
    expect(find.textContaining('continues where it stopped'), findsOneWidget);
    expect(find.text('2.0 GB of 6.5 GB on this phone'), findsOneWidget);

    await tapText(tester, 'Continue download');
    expect(core.calls.last, 'startCatalogDownload ubuntu-desktop');
    // Only what is missing is announced to Android.
    expect(platform.calls.last, 'startDownloadKeeper 4482409472');
  });

  testWidgets('a running download can be cancelled', (tester) async {
    await pumpApp(tester);
    await openCatalog(tester);
    await tapText(tester, 'Download');
    core.downloads.add(downloadEvent(DownloadState.downloading, bytesDone: 5));
    await tester.pump();

    await tapText(tester, 'Cancel download');
    expect(core.calls.last, 'cancelDownload ubuntu-26.04.1-desktop-amd64.iso');
    core.downloads.add(downloadEvent(DownloadState.cancelled));
    await settle(tester);
    expect(find.textContaining('download cancelled'), findsOneWidget);
    expect(find.text('What had been downloaded was deleted.'), findsOneWidget);
  });

  testWidgets('a download that cannot be kept alive is not left running', (
    tester,
  ) async {
    platform.keeperFailure = const PlatformFailure(
      code: 'DOWNLOAD_KEEPER_REFUSED',
      detail: 'Android did not accept the download job.',
      hint: 'Keep BootPilot open and start the download again.',
    );
    await pumpApp(tester);
    await openCatalog(tester);
    await tapText(tester, 'Download');

    expect(core.calls, [
      'startCatalogDownload ubuntu-desktop',
      'cancelDownload ubuntu-26.04.1-desktop-amd64.iso',
    ]);
    expect(
      find.text('Android did not accept the download job.'),
      findsOneWidget,
    );
  });

  testWidgets('a downloaded image can be deleted from the phone', (
    tester,
  ) async {
    core.catalogItems = [catalogItem(downloaded: ubuntuFile), windowsItem()];
    await pumpApp(tester);
    await openCatalog(tester);

    await tester.tap(
      find.byTooltip('Delete the download of Ubuntu Desktop 26.04.1 LTS'),
    );
    await settle(tester);
    expect(
      find.text(
        'ubuntu-26.04.1-desktop-amd64.iso will be removed from this phone.',
      ),
      findsOneWidget,
    );
    await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
    await settle(tester);

    expect(core.calls, ['deleteDownload ubuntu-26.04.1-desktop-amd64.iso']);
    expect(find.text('Use'), findsNothing);
    expect(find.text('Download'), findsOneWidget);
  });

  testWidgets(
    "Windows 11 is fetched with the link Microsoft's page hands out",
    (tester) async {
      await pumpApp(tester);
      await openCatalog(tester);
      await tapText(tester, 'Get from Microsoft');

      expect(platform.calls, [
        'captureLink https://www.microsoft.com/software-download/windows11',
        'startDownloadKeeper 0',
      ]);
      // The link goes to the core, which decides whether to accept it.
      expect(core.calls, ['startCatalogDownload windows-11 $windowsLink']);

      core.downloads.add(
        downloadEvent(
          DownloadState.downloading,
          id: 'Win11_26H2_English_x64.iso',
          bytesDone: 100,
          bytesTotal: 0,
        ),
      );
      await tester.pump();
      expect(find.text('Downloading Windows 11 26H2'), findsOneWidget);
    },
  );

  testWidgets("backing out of Microsoft's page starts nothing", (tester) async {
    platform.capturedLink = null;
    await pumpApp(tester);
    await openCatalog(tester);
    await tapText(tester, 'Get from Microsoft');

    expect(core.calls, isEmpty);
    expect(
      tester
          .widget<FilledButton>(
            find.widgetWithText(FilledButton, 'Get from Microsoft'),
          )
          .onPressed,
      isNotNull,
    );
  });

  testWidgets('a link the core refuses is reported, not downloaded', (
    tester,
  ) async {
    core.downloadRefusal = const ApiError(
      code: 'LINK_REFUSED',
      detail:
          'the link is not an image download from Microsoft: it points to a '
          "server that is not Microsoft's download server",
      recoverable: false,
      hint: "Choose the image on Microsoft's page again.",
    );
    await pumpApp(tester);
    await openCatalog(tester);
    await tapText(tester, 'Get from Microsoft');

    expect(
      find.textContaining('not an image download from Microsoft'),
      findsOneWidget,
    );
    expect(
      platform.calls.where((call) => call.startsWith('startDownload')),
      isEmpty,
    );
  });

  testWidgets('an image the catalog allows only on a multiboot drive cannot be '
      'written as a single drive', (tester) async {
    const windowsFile = DownloadedFile(
      name: 'Win11_26H2_English_x64.iso',
      uri: 'file:///downloads/Win11_26H2_English_x64.iso',
      bytes: 7200000000,
    );
    core.catalogItems = [catalogItem(), windowsItem(downloaded: windowsFile)];
    await pumpApp(tester);
    await openCatalog(tester);
    await tapText(tester, 'Use');
    await chooseDrive(tester);

    expect(
      find.text('Windows 11 26H2 cannot be written as a single bootable drive'),
      findsOneWidget,
    );
    expect(primaryButton(tester).onPressed, isNull);

    await chooseMultiboot(tester);
    expect(find.textContaining('cannot be written'), findsNothing);
  });

  testWidgets('Ventoy is downloaded from the prompt that asks for it', (
    tester,
  ) async {
    await pumpApp(tester);
    await chooseMultiboot(tester);
    await chooseImageAndCheckDrive(tester);

    expect(primaryButton(tester).onPressed, isNull);
    await tapText(tester, 'Download Ventoy 1.1.18');
    expect(core.calls, ['startVentoyDownload']);

    core.downloads.add(
      downloadEvent(
        DownloadState.downloading,
        id: 'ventoy-1.1.18-linux.tar.gz',
        bytesDone: 10160274,
        bytesTotal: 20320548,
      ),
    );
    await tester.pump();
    expect(find.text('Downloading Ventoy 1.1.18'), findsOneWidget);
    expect(primaryButton(tester).onPressed, isNull);

    core.ventoyOnPhone = ventoyFile;
    core.downloads.add(
      downloadEvent(
        DownloadState.done,
        id: 'ventoy-1.1.18-linux.tar.gz',
        file: ventoyFile,
      ),
    );
    await settle(tester);
    expect(
      find.text('Downloaded and verified. It is on this phone.'),
      findsOneWidget,
    );

    // Setting the drive up uses the downloaded release.
    await tester.tap(
      find.descendant(
        of: find.byKey(const ValueKey('primary-action')),
        matching: find.bySubtype<FilledButton>(),
      ),
    );
    await settle(tester);
    // The downloaded release is opened by the core, not handed over.
    expect(
      core.calls.last,
      'startPlan own_file multiboot usb=41 file=ubuntu.iso ventoyFile=false',
    );
    expect(platform.calls.where((call) => call.contains('ventoy')), isEmpty);
  });

  testWidgets('a download that kept running is shown again after a restart', (
    tester,
  ) async {
    core.catalogItems = [catalogItem(), windowsItem()];
    core.latestDownloadEvent = downloadEvent(
      DownloadState.downloading,
      bytesDone: 3241204736,
    );
    await pumpApp(tester);

    // On the plan screen, without opening the catalog.
    expect(find.textContaining('3.2 GB of 6.5 GB'), findsOneWidget);
  });

  testWidgets('at 200% text size the catalog does not overflow', (
    tester,
  ) async {
    tester.view.physicalSize = const Size(360, 640);
    tester.view.devicePixelRatio = 1;
    tester.platformDispatcher.textScaleFactorTestValue = 2;
    addTearDown(tester.view.reset);
    addTearDown(tester.platformDispatcher.clearAllTestValues);

    core.catalogItems = [
      catalogItem(downloaded: ubuntuFile),
      catalogItem(id: 'other', name: 'Linux Mint Cinnamon', partialBytes: 5),
      windowsItem(),
    ];
    await pumpApp(tester);
    await openCatalog(tester);
    core.downloads.add(downloadEvent(DownloadState.downloading, bytesDone: 9));
    await tester.pump();
    expect(tester.takeException(), isNull);
  });
}
