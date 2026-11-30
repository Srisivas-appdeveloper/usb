import 'dart:async';
import 'dart:convert';

import 'package:bootpilot/core/core_api.dart';
import 'package:bootpilot/platform/platform_bridge.dart';

const stick = UsbDeviceInfo(
  deviceId: 1002,
  vendorId: 0x0781,
  productId: 0x5581,
  manufacturer: 'SanDisk',
  product: 'Ultra',
);

const image = PickedImage(
  uri: 'content://downloads/ubuntu.iso',
  name: 'ubuntu.iso',
  sizeBytes: 6200000000,
);

DeviceReport report({
  String? blockedReason,
  List<String> warnings = const [],
  Library? multiboot,
  String? libraryProblem,
  String? multibootUnsupported,
}) => DeviceReport(
  vendor: 'SanDisk',
  product: 'Ultra',
  capacityBytes: 30752636928,
  capacityExact: '30,752,636,928',
  capacityRounded: '30.8 GB',
  blockSize: 512,
  removable: blockedReason == null,
  blockedReason: blockedReason,
  warnings: warnings,
  multiboot: multiboot,
  libraryProblem: libraryProblem,
  multibootUnsupported: multibootUnsupported,
);

/// A multiboot drive holding two images in its images folder.
const library = Library(
  folder: 'BootPilot',
  images: [
    LibraryItem(name: 'ubuntu.iso', bytes: 6200000000),
    LibraryItem(name: 'Win11.iso', bytes: 5800000000),
  ],
  loose: [],
  imagesBytes: 12000000000,
  otherBytes: 0,
  freeBytes: 18700000000,
  roomBytes: 18700000000,
  totalBytes: 30700000000,
  lostBytes: 0,
);

const looseNotice =
    '2 images are outside the BootPilot folder. The boot menu lists them for '
    'now; once the folder is in use it shows only the folder. Moving them '
    'into the folder renames them; nothing is copied or deleted.';

/// A multiboot drive from before the images folder: two images in its top
/// folder, and files of the user's beside them.
const olderLibrary = Library(
  folder: 'BootPilot',
  images: [],
  loose: [
    LibraryItem(name: 'mint.iso', bytes: 2900000000),
    LibraryItem(name: 'rescue.img', bytes: 800000000),
  ],
  looseNotice: looseNotice,
  imagesBytes: 0,
  otherBytes: 9100000000,
  freeBytes: 21600000000,
  roomBytes: 21599000000,
  totalBytes: 30700000000,
  lostBytes: 0,
);

const ventoyArchive = PickedImage(
  uri: 'content://downloads/ventoy',
  name: 'ventoy-1.1.18-linux.tar.gz',
  sizeBytes: 20320548,
);

JobEvent jobEvent(
  FlashState state, {
  double progress = 0,
  int bytesDone = 0,
  String? message,
  ConfirmPrompt? confirm,
  ApiError? error,
}) => JobEvent(
  jobId: 'j_1',
  state: state,
  progress: progress,
  bytesDone: bytesDone,
  bytesTotal: 6200000000,
  speedBps: 25000000,
  etaS: 124,
  message: message,
  confirm: confirm,
  error: error,
);

const prompt = ConfirmPrompt(
  vendor: 'SanDisk',
  product: 'Ultra',
  capacityExact: '30,752,636,928',
  capacityRounded: '30.8 GB',
  imageName: 'ubuntu.iso',
  imageBytes: 6200000000,
  warnings: [],
  resumeFromBytes: 0,
);

/// A catalog entry as the core describes it.
CatalogItem catalogItem({
  String id = 'ubuntu-desktop',
  String name = 'Ubuntu Desktop',
  String version = '26.04.1 LTS',
  CatalogKind kind = CatalogKind.linux,
  String? fileName = 'ubuntu-26.04.1-desktop-amd64.iso',
  int? sizeBytes = 6482409472,
  String? capturePage,
  bool allowsRaw = true,
  bool allowsMultiboot = true,
  DownloadedFile? downloaded,
  int? partialBytes,
}) => CatalogItem(
  id: id,
  name: name,
  version: version,
  kind: kind,
  summary: 'A general-purpose desktop.',
  fileName: fileName,
  sizeBytes: sizeBytes,
  capturePage: capturePage,
  allowsRaw: allowsRaw,
  allowsMultiboot: allowsMultiboot,
  license: 'Mostly free software',
  homepage: 'https://example.invalid/',
  downloaded: downloaded,
  partialBytes: partialBytes,
);

const windowsLink =
    'https://software.download.prss.microsoft.com/dbazure/Win11_26H2_English_x64.iso?t=token';

CatalogItem windowsItem({DownloadedFile? downloaded}) => catalogItem(
  id: 'windows-11',
  name: 'Windows 11',
  version: '26H2',
  kind: CatalogKind.windows,
  fileName: null,
  sizeBytes: null,
  capturePage: 'https://www.microsoft.com/software-download/windows11',
  allowsRaw: false,
  downloaded: downloaded,
);

const ubuntuFile = DownloadedFile(
  name: 'ubuntu-26.04.1-desktop-amd64.iso',
  uri: 'file:///downloads/ubuntu-26.04.1-desktop-amd64.iso',
  bytes: 6482409472,
);

const ventoyFile = DownloadedFile(
  name: 'ventoy-1.1.18-linux.tar.gz',
  uri: 'file:///downloads/ventoy-1.1.18-linux.tar.gz',
  bytes: 20320548,
);

DownloadEvent downloadEvent(
  DownloadState state, {
  String id = 'ubuntu-26.04.1-desktop-amd64.iso',
  int bytesDone = 0,
  int bytesTotal = 6482409472,
  String? message,
  ApiError? error,
  DownloadedFile? file,
}) => DownloadEvent(
  downloadId: id,
  state: state,
  progress: bytesTotal == 0 ? 0 : bytesDone / bytesTotal,
  bytesDone: bytesDone,
  bytesTotal: bytesTotal,
  speedBps: 12000000,
  etaS: 300,
  message: message,
  error: error,
  file: file,
);

class FakePlatform implements PlatformBridge {
  bool hostSupported = true;
  bool grantUsb = true;
  List<UsbDeviceInfo> devices = [stick];
  PickedImage? nextImage = image;

  /// Every call that changes platform state, in order.
  final calls = <String>[];

  @override
  Future<String> stateDir() async => '/state';

  @override
  Future<bool> usbHostSupported() async => hostSupported;

  @override
  Future<List<UsbDeviceInfo>> listUsb() async => devices;

  @override
  Future<bool> requestUsb(int deviceId) async => grantUsb;

  @override
  Future<int> openUsb(int deviceId) async {
    calls.add('openUsb $deviceId');
    return 41;
  }

  @override
  Future<void> closeUsb(int deviceId) async => calls.add('closeUsb $deviceId');

  @override
  Future<PickedImage?> pickImage() async => nextImage;

  @override
  Future<int> openImage(String uri) async {
    calls.add('openImage $uri');
    return 42;
  }

  @override
  Future<void> startFlashService(int deviceId) async =>
      calls.add('startFlashService $deviceId');

  @override
  Future<bool> requestNotifications() async => true;

  @override
  Future<String> downloadsDir() async => '/downloads';

  /// Set to make Android refuse to keep a download alive.
  PlatformFailure? keeperFailure;

  @override
  Future<void> startDownloadKeeper(int bytes) async {
    if (keeperFailure != null) throw keeperFailure!;
    calls.add('startDownloadKeeper $bytes');
  }

  /// The link the download page hands out; null as if the user backed out.
  String? capturedLink = windowsLink;

  @override
  Future<String?> captureLink(String page) async {
    calls.add('captureLink $page');
    return capturedLink;
  }

  @override
  Stream<void> usbChanges() => const Stream.empty();
}

class FakeCore implements CoreApi {
  DeviceReport nextReport = report();
  InterruptedJob? interrupted;
  JobEvent? latest;

  /// The digits the confirm gate accepts.
  String confirmCode = '6928';

  final events = StreamController<JobEvent>.broadcast();
  final calls = <String>[];

  List<CatalogItem> catalogItems = [catalogItem(), windowsItem()];
  DownloadedFile? ventoyOnPhone;
  DownloadEvent? latestDownloadEvent;

  /// Why the core refuses to start a download, if it should.
  ApiError? downloadRefusal;
  final downloads = StreamController<DownloadEvent>.broadcast();

  @override
  Future<List<CatalogItem>> catalog() async => catalogItems;

  @override
  Future<String> startCatalogDownload(
    String entryId, {
    String? capturedLink,
  }) async {
    if (downloadRefusal != null) throw downloadRefusal!;
    calls.add(
      'startCatalogDownload $entryId'
      '${capturedLink == null ? '' : ' $capturedLink'}',
    );
    return entryId == 'windows-11'
        ? 'Win11_26H2_English_x64.iso'
        : 'ubuntu-26.04.1-desktop-amd64.iso';
  }

  @override
  Future<String> startVentoyDownload() async {
    calls.add('startVentoyDownload');
    return 'ventoy-1.1.18-linux.tar.gz';
  }

  @override
  Future<DownloadedFile?> downloadedVentoy() async => ventoyOnPhone;

  @override
  Stream<DownloadEvent> downloadEvents(String downloadId) {
    final controller = StreamController<DownloadEvent>();
    if (latestDownloadEvent != null) controller.add(latestDownloadEvent!);
    final forwarding = downloads.stream.listen(controller.add);
    controller.onCancel = forwarding.cancel;
    return controller.stream;
  }

  @override
  Future<void> cancelDownload(String downloadId) async =>
      calls.add('cancelDownload $downloadId');

  @override
  Future<DownloadEvent?> latestDownload() async => latestDownloadEvent;

  @override
  Future<void> deleteDownload(String fileName) async {
    calls.add('deleteDownload $fileName');
    catalogItems = [
      for (final item in catalogItems)
        if (item.downloaded?.name == fileName || item.fileName == fileName)
          catalogItem(
            id: item.id,
            name: item.name,
            version: item.version,
            kind: item.kind,
            fileName: item.fileName,
            sizeBytes: item.sizeBytes,
            capturePage: item.capturePage,
            allowsRaw: item.allowsRaw,
            allowsMultiboot: item.allowsMultiboot,
          )
        else
          item,
    ];
  }

  @override
  Future<DeviceReport> probeUsb(int usbFd) async {
    await _readFolders();
    return nextReport;
  }

  /// What the core reports of reading the drive's folders whenever it
  /// does, and something for it to wait for after that, so that a test
  /// can look at the app while the drive is being checked.
  List<DriveCheck> nextDriveChecks = const [];
  Completer<void>? checkGate;

  Future<void> _readFolders() async {
    for (final progress in nextDriveChecks) {
      _driveChecks.add(progress);
      await Future<void>.delayed(Duration.zero);
    }
    await checkGate?.future;
  }

  final _driveChecks = StreamController<DriveCheck>.broadcast();

  @override
  Stream<DriveCheck> driveCheckEvents() => _driveChecks.stream;

  /// Why the core refuses the plan when it is validated, if it should.
  ApiError? planProblem;

  /// The warnings the core attaches to a validated plan.
  List<String> planWarnings = const [];

  /// The context of the last plan that was validated.
  PlanContext? lastPlanContext;

  static const nextSteps = [
    'Unplug the drive from the phone once BootPilot says it is done.',
    'Choose the USB drive in the boot menu.',
  ];

  String _title(CatalogItem item) => '${item.name} ${item.version}';

  @override
  Future<String> makePlan({String? catalogId, required PlanMode mode}) async {
    final item = catalogItems.where((item) => item.id == catalogId).firstOrNull;
    if (item != null && mode == PlanMode.raw && !item.allowsRaw) {
      throw ApiError(
        code: 'PLAN_MODE_NOT_ALLOWED',
        detail: '${_title(item)} cannot be written as a single bootable drive',
        recoverable: false,
        hint: 'Change the kind of drive to a multiboot drive.',
      );
    }
    if (item != null && mode == PlanMode.multiboot && !item.allowsMultiboot) {
      throw ApiError(
        code: 'PLAN_MODE_NOT_ALLOWED',
        detail: '${_title(item)} cannot be copied onto a multiboot drive',
        recoverable: false,
        hint: 'Change the kind of drive to a single bootable drive.',
      );
    }
    return jsonEncode({'image': catalogId ?? 'own_file', 'mode': mode.name});
  }

  @override
  Future<PlanPreview> validatePlan(String planJson, PlanContext context) async {
    lastPlanContext = context;
    if (planProblem != null) throw planProblem!;
    final plan = jsonDecode(planJson) as Map<String, dynamic>;
    final id = plan['image'] == 'own_file' ? null : plan['image'] as String;
    final mode = PlanMode.values.byName(plan['mode'] as String);
    final item = catalogItems.where((item) => item.id == id).firstOrNull;
    final title = item != null
        ? _title(item)
        : context.ownFileName ?? 'the image you choose';
    final drive = context.drive?.name ?? 'the drive you choose';
    final adding =
        mode == PlanMode.multiboot && context.drive?.multibootImages != null;
    return PlanPreview(
      catalogId: id,
      mode: mode,
      summary: adding
          ? '$title will be copied onto $drive. Nothing on the drive is erased.'
          : '$drive will be erased for $title.',
      erasesDrive: !adding,
      warnings: planWarnings,
      nextSteps: nextSteps,
    );
  }

  @override
  Future<String> startPlan({
    required String planJson,
    required int usbFd,
    int? ownFileFd,
    String? ownFileName,
    int? ventoyArchiveFd,
  }) async {
    final plan = jsonDecode(planJson) as Map<String, dynamic>;
    calls.add(
      'startPlan ${plan['image']} ${plan['mode']} usb=$usbFd '
      'file=${ownFileName ?? '-'} ventoyFile=${ventoyArchiveFd != null}',
    );
    return 'j_1';
  }

  @override
  Future<List<CatalogItem>> wizardImages(WizardGoal goal) async => [
    for (final item in catalogItems)
      if (item.kind ==
          switch (goal) {
            WizardGoal.linux => CatalogKind.linux,
            WizardGoal.windows => CatalogKind.windows,
            WizardGoal.repair => CatalogKind.rescue,
            WizardGoal.ownFile => null,
          })
        item,
  ];

  @override
  Future<List<WizardLayout>> wizardLayouts(String? catalogId) async {
    final item = catalogItems.where((item) => item.id == catalogId).firstOrNull;
    return [
      WizardLayout(
        mode: PlanMode.raw,
        allowed: item?.allowsRaw ?? true,
        title: 'Only this',
        detail: item?.allowsRaw ?? true
            ? 'The image is written over the whole drive.'
            : 'Not possible: ${_title(item!)} only starts from a multiboot '
                  'drive.',
      ),
      WizardLayout(
        mode: PlanMode.multiboot,
        allowed: item?.allowsMultiboot ?? true,
        title: 'Several, to choose from',
        detail: 'The drive is set up once with Ventoy.',
      ),
    ];
  }

  static const laptops = [
    LaptopHit(
      maker: 'Lenovo',
      lines: ['ThinkPad'],
      bootMenu: 'F12 when the logo screen is shown.',
      setup: 'F1, pressed repeatedly when the logo screen is shown.',
      secureBoot: null,
      tpm: 'In the settings: Security > Security Chip.',
      notes: ['Taken from three user guides.'],
      sources: ['https://download.lenovo.com/guide.pdf'],
    ),
    LaptopHit(
      maker: 'ASUS',
      lines: [],
      bootMenu: 'Hold Esc and press the power button.',
      setup: null,
      secureBoot: null,
      tpm: null,
      notes: [],
      sources: ['https://www.asus.com/support/faq/1/'],
    ),
  ];

  @override
  Future<List<LaptopHit>> advisorSearch(String query) async {
    calls.add('advisorSearch $query');
    final wanted = query.trim().toLowerCase();
    return [
      for (final laptop in laptops)
        if (wanted.isEmpty ||
            '${laptop.maker} ${laptop.lines.join(' ')}'.toLowerCase().contains(
              wanted,
            ))
          laptop,
    ];
  }

  @override
  Future<Library> deleteLibraryImage({
    required int usbFd,
    required String name,
  }) async {
    calls.add('deleteLibraryImage $name');
    await _readFolders();
    final had = nextReport.multiboot!;
    final gone = had.images.firstWhere((image) => image.name == name);
    final left = Library(
      folder: had.folder,
      images: [
        for (final image in had.images)
          if (image.name != name) image,
      ],
      loose: had.loose,
      looseNotice: had.looseNotice,
      imagesBytes: had.imagesBytes - gone.bytes,
      otherBytes: had.otherBytes,
      freeBytes: had.freeBytes + gone.bytes,
      roomBytes: had.roomBytes + gone.bytes,
      totalBytes: had.totalBytes,
      lostBytes: 0,
    );
    nextReport = report(multiboot: left);
    return left;
  }

  /// Set to make the next move fail, as the core does when a name is
  /// taken in the folder.
  ApiError? moveError;

  @override
  Future<Library> moveLibraryImages({required int usbFd}) async {
    calls.add('moveLibraryImages');
    if (moveError != null) throw moveError!;
    final had = nextReport.multiboot!;
    final moved = had.loose.fold(0, (sum, image) => sum + image.bytes);
    final now = Library(
      folder: had.folder,
      images: [...had.images, ...had.loose],
      loose: const [],
      imagesBytes: had.imagesBytes + moved,
      otherBytes: had.otherBytes - moved,
      freeBytes: had.freeBytes,
      roomBytes: had.roomBytes,
      totalBytes: had.totalBytes,
      lostBytes: 0,
    );
    nextReport = report(multiboot: now);
    return now;
  }

  @override
  VentoyRelease ventoyRelease() => const VentoyRelease(
    version: '1.1.18',
    fileName: 'ventoy-1.1.18-linux.tar.gz',
    url: 'https://example.invalid/ventoy-1.1.18-linux.tar.gz',
  );

  @override
  Future<String> resumeFlash({required int usbFd, required int imageFd}) async {
    calls.add('resumeFlash $usbFd $imageFd');
    return 'j_1';
  }

  @override
  Stream<JobEvent> jobEvents(String jobId) {
    // Like the real core, a subscription starts with the latest event.
    final controller = StreamController<JobEvent>();
    if (latest != null) controller.add(latest!);
    final forwarding = events.stream.listen(controller.add);
    controller.onCancel = forwarding.cancel;
    return controller.stream;
  }

  @override
  Future<void> confirmWipe(String jobId, String typedDigits) async {
    calls.add('confirmWipe $typedDigits');
    if (typedDigits != confirmCode) {
      throw const ApiError(
        code: 'CONFIRM_MISMATCH',
        detail: "the digits typed do not match the drive's capacity",
        recoverable: true,
        hint:
            "Type the last 4 digits of the drive's capacity in bytes exactly as shown.",
      );
    }
  }

  @override
  Future<void> cancelJob(String jobId) async => calls.add('cancelJob');

  @override
  Future<JobEvent?> latestJob() async => latest;

  @override
  Future<InterruptedJob?> interruptedJob() async => interrupted;

  @override
  Future<void> discardInterruptedJob() async {
    calls.add('discardInterruptedJob');
    interrupted = null;
  }
}
