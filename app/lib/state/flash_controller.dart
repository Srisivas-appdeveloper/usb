import 'dart:async';

import 'package:flutter/foundation.dart';

import '../core/core_api.dart';
import '../platform/platform_bridge.dart';
import 'failure.dart';

/// Owns the image selection and the flash job shown by the UI.
class FlashController extends ChangeNotifier {
  FlashController({required this.core, required this.platform});

  final CoreApi core;
  final PlatformBridge platform;

  StreamSubscription<JobEvent>? _events;

  /// The image of the plan: a file of the user's own, or else a catalog
  /// entry by its id. At most one of the two is set.
  PickedImage? image;
  String? catalogId;

  /// How the image is to end up on the drive.
  PlanMode mode = PlanMode.raw;

  /// A Ventoy release the user chose as a file, to set a drive up as a
  /// multiboot drive. Without one the core uses the downloaded release.
  PickedImage? ventoyArchive;

  /// What the core said to do with the finished drive, kept from the plan
  /// the running job was started from.
  List<String> nextSteps = const [];
  bool starting = false;

  /// Why the last attempt to pick an image or start a job failed.
  AppFailure? failure;

  /// The job on screen: running, or ended and not yet dismissed.
  String? jobId;
  JobEvent? event;

  /// What the job said it would write and where, kept for the screens that
  /// follow the confirmation.
  ConfirmPrompt? prompt;

  /// The job's last event before it ended, which says how far it got.
  JobEvent? lastRunning;

  /// A flash that stopped part-way and can be resumed.
  InterruptedJob? interrupted;

  /// Picks up a job that kept running while the UI was away, or finds an
  /// interrupted one to offer for resuming.
  Future<void> init() async {
    try {
      final latest = await core.latestJob();
      if (latest != null && !latest.state.isTerminal) {
        _attach(latest.jobId);
      } else {
        interrupted = await core.interruptedJob();
      }
    } catch (error) {
      failure = AppFailure.from(error);
    }
    notifyListeners();
  }

  Future<void> pickImage() async {
    failure = null;
    try {
      final picked = await platform.pickImage();
      if (picked != null) {
        image = picked;
        catalogId = null;
      }
    } catch (error) {
      failure = AppFailure.from(error);
    }
    notifyListeners();
  }

  /// Makes a catalog entry the image of the plan.
  void useCatalog(String id) {
    failure = null;
    catalogId = id;
    image = null;
    notifyListeners();
  }

  /// Takes the image and the kind of drive from a plan the core has
  /// validated. [ownFile] is the file a plan for a file of the user's own
  /// was made with.
  void applyPlan(PlanPreview plan, {PickedImage? ownFile}) {
    failure = null;
    mode = plan.mode;
    if (plan.catalogId != null) {
      catalogId = plan.catalogId;
      image = null;
    } else {
      catalogId = null;
      image = ownFile ?? image;
    }
    notifyListeners();
  }

  void setMode(PlanMode value) {
    mode = value;
    notifyListeners();
  }

  Future<void> pickVentoyArchive() async {
    failure = null;
    try {
      ventoyArchive = await platform.pickImage() ?? ventoyArchive;
    } catch (error) {
      failure = AppFailure.from(error);
    }
    notifyListeners();
  }

  /// Starts the job the plan describes on [deviceId], or resumes the
  /// interrupted flash from the image at [resumeUri].
  ///
  /// The core checks the plan again and decides what the job is. A single
  /// bootable drive, the resuming of one, and a multiboot drive that has to
  /// be set up wait for the wipe confirmation; an image added to a drive
  /// that already is a multiboot drive erases nothing and starts copying.
  /// The Ventoy file the user chose is handed over only [withVentoyFile].
  Future<void> start(
    int deviceId, {
    String? resumeUri,
    bool withVentoyFile = false,
    List<String> nextSteps = const [],
  }) async {
    final resuming = interrupted != null;
    if (starting) return;
    if (resuming ? resumeUri == null : image == null && catalogId == null) {
      return;
    }
    starting = true;
    failure = null;
    notifyListeners();

    try {
      await platform.requestNotifications();
      final usbFd = await platform.openUsb(deviceId);
      final String id;
      try {
        if (resuming) {
          id = await core.resumeFlash(
            usbFd: usbFd,
            imageFd: await platform.openImage(resumeUri!),
          );
        } else {
          final own = image;
          final archive = withVentoyFile ? ventoyArchive : null;
          id = await core.startPlan(
            planJson: await core.makePlan(catalogId: catalogId, mode: mode),
            usbFd: usbFd,
            ownFileFd: own == null ? null : await platform.openImage(own.uri),
            ownFileName: own?.name,
            ventoyArchiveFd: archive == null
                ? null
                : await platform.openImage(archive.uri),
          );
        }
      } catch (_) {
        await platform.closeUsb(deviceId);
        rethrow;
      }
      _attach(id);
      this.nextSteps = nextSteps;
      try {
        // From here the service owns the USB connection and closes it when
        // the job ends.
        await platform.startFlashService(deviceId);
      } catch (_) {
        // Without the service the job could be killed mid-write, so it is
        // cancelled before anything has been written.
        await core.cancelJob(id);
        await core.jobEvents(id).firstWhere((event) => event.state.isTerminal);
        await platform.closeUsb(deviceId);
        dismissJob();
        rethrow;
      }
    } catch (error) {
      failure = AppFailure.from(error);
    } finally {
      starting = false;
      notifyListeners();
    }
  }

  /// Submits the digits typed on the confirm-wipe screen. Returns the
  /// core's objection, or null once the job may proceed.
  Future<AppFailure?> confirm(String typedDigits) async {
    try {
      await core.confirmWipe(jobId!, typedDigits);
      return null;
    } catch (error) {
      return AppFailure.from(error);
    }
  }

  Future<void> cancel() async {
    try {
      await core.cancelJob(jobId!);
    } catch (error) {
      failure = AppFailure.from(error);
      notifyListeners();
    }
  }

  /// Leaves the result of a finished job and returns to the start screen.
  void dismissJob() {
    _events?.cancel();
    _events = null;
    jobId = null;
    event = null;
    prompt = null;
    lastRunning = null;
    nextSteps = const [];
    notifyListeners();
  }

  Future<void> discardInterrupted() async {
    try {
      await core.discardInterruptedJob();
      interrupted = null;
    } catch (error) {
      failure = AppFailure.from(error);
    }
    notifyListeners();
  }

  void _attach(String id) {
    _events?.cancel();
    jobId = id;
    event = null;
    prompt = null;
    lastRunning = null;
    interrupted = null;
    _events = core.jobEvents(id).listen((next) async {
      event = next;
      prompt = next.confirm ?? prompt;
      if (!next.state.isTerminal) lastRunning = next;
      notifyListeners();
      if (next.state.isTerminal) {
        try {
          interrupted = await core.interruptedJob();
        } catch (error) {
          failure = AppFailure.from(error);
        }
        notifyListeners();
      }
    });
  }

  @override
  void dispose() {
    _events?.cancel();
    super.dispose();
  }
}
