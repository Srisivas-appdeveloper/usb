import '../bridge/api.dart' as bridge;

export '../bridge/api.dart'
    show
        ApiError,
        CatalogItem,
        CatalogKind,
        ConfirmPrompt,
        DeviceReport,
        DownloadEvent,
        DownloadState,
        DownloadedFile,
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

  /// The catalog of downloadable images, with what is on the phone.
  Future<List<bridge.CatalogItem>> catalog();

  /// Starts downloading a catalog entry and returns the download's id.
  /// [capturedLink] is the link taken from the entry's download page, for
  /// entries that need one.
  Future<String> startCatalogDownload(String entryId, {String? capturedLink});

  /// Starts downloading the Ventoy release and returns the download's id.
  Future<String> startVentoyDownload();

  /// The Ventoy release, if it has been downloaded.
  Future<bridge.DownloadedFile?> downloadedVentoy();

  Stream<bridge.DownloadEvent> downloadEvents(String downloadId);

  Future<void> cancelDownload(String downloadId);

  Future<bridge.DownloadEvent?> latestDownload();

  /// Deletes a downloaded file, or the unfinished download of that name.
  Future<void> deleteDownload(String fileName);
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

  @override
  Future<List<bridge.CatalogItem>> catalog() => bridge.catalog();

  @override
  Future<String> startCatalogDownload(String entryId, {String? capturedLink}) =>
      bridge.startCatalogDownload(entryId: entryId, capturedLink: capturedLink);

  @override
  Future<String> startVentoyDownload() => bridge.startVentoyDownload();

  @override
  Future<bridge.DownloadedFile?> downloadedVentoy() =>
      bridge.downloadedVentoy();

  @override
  Stream<bridge.DownloadEvent> downloadEvents(String downloadId) =>
      bridge.downloadEvents(downloadId: downloadId);

  @override
  Future<void> cancelDownload(String downloadId) =>
      bridge.cancelDownload(downloadId: downloadId);

  @override
  Future<bridge.DownloadEvent?> latestDownload() => bridge.latestDownload();

  @override
  Future<void> deleteDownload(String fileName) =>
      bridge.deleteDownload(fileName: fileName);
}

extension DownloadStateX on bridge.DownloadState {
  bool get isTerminal =>
      this == bridge.DownloadState.done ||
      this == bridge.DownloadState.failed ||
      this == bridge.DownloadState.cancelled;
}

extension FlashStateX on bridge.FlashState {
  bool get isTerminal =>
      this == bridge.FlashState.done ||
      this == bridge.FlashState.failed ||
      this == bridge.FlashState.cancelled;
}
