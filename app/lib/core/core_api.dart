import '../bridge/api.dart' as bridge;

export '../bridge/api.dart'
    show
        ApiError,
        ConfirmPrompt,
        DeviceReport,
        FlashState,
        InterruptedJob,
        JobEvent;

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
