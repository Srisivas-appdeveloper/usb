import 'dart:async';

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

/// A multiboot drive holding two images.
const library = Library(
  images: [
    LibraryItem(name: 'ubuntu.iso', bytes: 6200000000),
    LibraryItem(name: 'Win11.iso', bytes: 5800000000),
  ],
  freeBytes: 18700000000,
  totalBytes: 30700000000,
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

  @override
  Future<DeviceReport> probeUsb(int usbFd) async => nextReport;

  @override
  Future<String> startRawFlash({
    required int usbFd,
    required int imageFd,
    required String imageName,
  }) async {
    calls.add('startRawFlash $usbFd $imageFd $imageName');
    return 'j_1';
  }

  @override
  Future<String> startMultiboot({
    required int usbFd,
    required int imageFd,
    required String imageName,
    int? ventoyArchiveFd,
  }) async {
    calls.add(
      'startMultiboot $usbFd $imageFd $imageName '
      '${ventoyArchiveFd == null ? 'add' : 'setup'}',
    );
    return 'j_1';
  }

  @override
  Future<Library> deleteLibraryImage({
    required int usbFd,
    required String name,
  }) async {
    calls.add('deleteLibraryImage $name');
    final left = Library(
      images: [
        for (final image in nextReport.multiboot!.images)
          if (image.name != name) image,
      ],
      freeBytes: nextReport.multiboot!.freeBytes,
      totalBytes: nextReport.multiboot!.totalBytes,
    );
    nextReport = report(multiboot: left);
    return left;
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
