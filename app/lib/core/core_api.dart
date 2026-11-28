import '../bridge/api.dart' as bridge;

export '../bridge/api.dart'
    show
        ApiError,
        ConfirmPrompt,
        DeviceReport,
        FlashState,
        InterruptedJob,
        JobEvent,
        Library,
        LibraryItem,
        VentoyRelease;

/// The Rust core as the UI sees it. An interface so screens and controllers
/// can be tested without the native library.
abstract interface class CoreApi {
  Future<bridge.DeviceReport> probeUsb(int usbFd);

  Future<String> startRawFlash({
    required int usbFd,
    required int imageFd,
    required String imageName,
  });

  Future<String> resumeFlash({required int usbFd, required int imageFd});

  /// Starts a multiboot job. With [ventoyArchiveFd] the drive is erased and
  /// set up first; without it the image is added to a Ventoy drive.
  Future<String> startMultiboot({
    required int usbFd,
    required int imageFd,
    required String imageName,
    int? ventoyArchiveFd,
  });

  /// Deletes an image from a multiboot drive and returns what is left.
  Future<bridge.Library> deleteLibraryImage({
    required int usbFd,
    required String name,
  });

  /// The Ventoy release multiboot drives are set up with.
  bridge.VentoyRelease ventoyRelease();

  Stream<bridge.JobEvent> jobEvents(String jobId);

  Future<void> confirmWipe(String jobId, String typedDigits);

  Future<void> cancelJob(String jobId);

  Future<bridge.JobEvent?> latestJob();

  Future<bridge.InterruptedJob?> interruptedJob();

  Future<void> discardInterruptedJob();
}

class RustCoreApi implements CoreApi {
  const RustCoreApi();

  @override
  Future<bridge.DeviceReport> probeUsb(int usbFd) =>
      bridge.probeUsb(usbFd: usbFd);

  @override
  Future<String> startRawFlash({
    required int usbFd,
    required int imageFd,
    required String imageName,
  }) => bridge.startRawFlash(
    usbFd: usbFd,
    imageFd: imageFd,
    imageName: imageName,
  );

  @override
  Future<String> resumeFlash({required int usbFd, required int imageFd}) =>
      bridge.resumeFlash(usbFd: usbFd, imageFd: imageFd);

  @override
  Future<String> startMultiboot({
    required int usbFd,
    required int imageFd,
    required String imageName,
    int? ventoyArchiveFd,
  }) => bridge.startMultiboot(
    usbFd: usbFd,
    imageFd: imageFd,
    imageName: imageName,
    ventoyArchiveFd: ventoyArchiveFd,
  );

  @override
  Future<bridge.Library> deleteLibraryImage({
    required int usbFd,
    required String name,
  }) => bridge.deleteLibraryImage(usbFd: usbFd, name: name);

  @override
  bridge.VentoyRelease ventoyRelease() => bridge.ventoyRelease();

  @override
  Stream<bridge.JobEvent> jobEvents(String jobId) =>
      bridge.jobEvents(jobId: jobId);

  @override
  Future<void> confirmWipe(String jobId, String typedDigits) =>
      bridge.confirmWipe(jobId: jobId, typedDigits: typedDigits);

  @override
  Future<void> cancelJob(String jobId) => bridge.cancelJob(jobId: jobId);

  @override
  Future<bridge.JobEvent?> latestJob() => bridge.latestJob();

  @override
  Future<bridge.InterruptedJob?> interruptedJob() => bridge.interruptedJob();

  @override
  Future<void> discardInterruptedJob() => bridge.discardInterruptedJob();
}

extension FlashStateX on bridge.FlashState {
  bool get isTerminal =>
      this == bridge.FlashState.done ||
      this == bridge.FlashState.failed ||
      this == bridge.FlashState.cancelled;
}
