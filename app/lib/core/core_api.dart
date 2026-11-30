import '../bridge/api.dart' as bridge;

export '../bridge/api.dart'
    show
        ApiError,
        CatalogItem,
        CatalogKind,
        ConfirmPrompt,
        DeviceReport,
        DriveCheck,
        DownloadEvent,
        DownloadState,
        DownloadedFile,
        FlashState,
        InterruptedJob,
        JobEvent,
        LaptopHit,
        Library,
        LibraryItem,
        PlanContext,
        PlanDrive,
        PlanMode,
        PlanPreview,
        VentoyRelease,
        WizardGoal,
        WizardLayout;

/// The Rust core as the UI sees it. An interface so screens and controllers
/// can be tested without the native library.
abstract interface class CoreApi {
  Future<bridge.DeviceReport> probeUsb(int usbFd);

  /// How far the core has come reading the folders of a drive, whenever
  /// it reads them: when a drive is checked, and before an image is
  /// deleted or moved.
  Stream<bridge.DriveCheck> driveCheckEvents();

  /// The plan for an image and a kind of drive, as plan.json. A null
  /// [catalogId] stands for a file of the user's own. Throws if the
  /// catalog does not allow the image to be written that way.
  Future<String> makePlan({String? catalogId, required bridge.PlanMode mode});

  /// Checks a plan and says what carrying it out would do.
  Future<bridge.PlanPreview> validatePlan(
    String planJson,
    bridge.PlanContext context,
  );

  /// Carries out a plan. The core checks it again against the drive and
  /// the image, and opens a catalog image itself; a file of the user's own
  /// is handed over as [ownFileFd]. [ventoyArchiveFd] is a Ventoy release
  /// the user chose as a file, for a drive that has to be set up.
  Future<String> startPlan({
    required String planJson,
    required int usbFd,
    int? ownFileFd,
    String? ownFileName,
    int? ventoyArchiveFd,
  });

  Future<String> resumeFlash({required int usbFd, required int imageFd});

  /// The catalog images that answer the wizard's second question.
  Future<List<bridge.CatalogItem>> wizardImages(bridge.WizardGoal goal);

  /// The answers to the wizard's third question for an image.
  Future<List<bridge.WizardLayout>> wizardLayouts(String? catalogId);

  /// Searches the bundled list of laptop boot keys.
  Future<List<bridge.LaptopHit>> advisorSearch(String query);

  /// Deletes an image from a multiboot drive and returns what is left.
  Future<bridge.Library> deleteLibraryImage({
    required int usbFd,
    required String name,
  });

  /// Moves the images in the top folder of a multiboot drive into its
  /// images folder, by renaming them, and returns what the drive holds.
  Future<bridge.Library> moveLibraryImages({required int usbFd});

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
  Stream<bridge.DriveCheck> driveCheckEvents() => bridge.driveCheckEvents();

  @override
  Future<String> makePlan({String? catalogId, required bridge.PlanMode mode}) =>
      bridge.makePlan(catalogId: catalogId, mode: mode);

  @override
  Future<bridge.PlanPreview> validatePlan(
    String planJson,
    bridge.PlanContext context,
  ) => bridge.validatePlan(planJson: planJson, context: context);

  @override
  Future<String> startPlan({
    required String planJson,
    required int usbFd,
    int? ownFileFd,
    String? ownFileName,
    int? ventoyArchiveFd,
  }) => bridge.startPlan(
    planJson: planJson,
    usbFd: usbFd,
    ownFileFd: ownFileFd,
    ownFileName: ownFileName,
    ventoyArchiveFd: ventoyArchiveFd,
  );

  @override
  Future<String> resumeFlash({required int usbFd, required int imageFd}) =>
      bridge.resumeFlash(usbFd: usbFd, imageFd: imageFd);

  @override
  Future<List<bridge.CatalogItem>> wizardImages(bridge.WizardGoal goal) =>
      bridge.wizardImages(goal: goal);

  @override
  Future<List<bridge.WizardLayout>> wizardLayouts(String? catalogId) =>
      bridge.wizardLayouts(catalogId: catalogId);

  @override
  Future<List<bridge.LaptopHit>> advisorSearch(String query) =>
      bridge.advisorSearch(query: query);

  @override
  Future<bridge.Library> deleteLibraryImage({
    required int usbFd,
    required String name,
  }) => bridge.deleteLibraryImage(usbFd: usbFd, name: name);

  @override
  Future<bridge.Library> moveLibraryImages({required int usbFd}) =>
      bridge.moveLibraryImages(usbFd: usbFd);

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
