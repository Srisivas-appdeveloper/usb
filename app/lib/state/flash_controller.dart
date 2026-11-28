import 'dart:async';

import 'package:flutter/foundation.dart';

import '../core/core_api.dart';
import '../plan/plan_sentence.dart';
import '../platform/platform_bridge.dart';
import 'failure.dart';

/// Owns the image selection and the flash job shown by the UI.
class FlashController extends ChangeNotifier {
  FlashController({required this.core, required this.platform});

  final CoreApi core;
  final PlatformBridge platform;

  StreamSubscription<JobEvent>? _events;

  PickedImage? image;

  /// How the image is to end up on the drive.
  PlanMode mode = PlanMode.raw;

  /// The Ventoy release archive the user picked, needed to set a drive up
  /// as a multiboot drive.
  PickedImage? ventoyArchive;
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
      image = await platform.pickImage() ?? image;
    } catch (error) {
      failure = AppFailure.from(error);
    }
    notifyListeners();
  }

  /// Makes a downloaded file the image of the plan.
  void useImage(PickedImage value) {
    failure = null;
    image = value;
    notifyListeners();
  }

  /// Makes a downloaded Ventoy release the one to set drives up with.
  void useVentoyArchive(PickedImage value) {
    ventoyArchive = value;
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

  /// Starts the job the plan describes on [deviceId].
  ///
  /// A raw flash, or the resuming of one, waits for the wipe confirmation.
  /// So does setting a drive up as a multiboot drive. Adding an image to a
  /// drive that [driveIsMultiboot] erases nothing and starts copying.
  Future<void> start(int deviceId, {required bool driveIsMultiboot}) async {
    final picked = image;
    if (picked == null || starting) return;
    starting = true;
    failure = null;
    notifyListeners();

    try {
      await platform.requestNotifications();
      final usbFd = await platform.openUsb(deviceId);
      final String id;
      try {
        final imageFd = await platform.openImage(picked.uri);
        if (interrupted != null) {
          id = await core.resumeFlash(usbFd: usbFd, imageFd: imageFd);
        } else if (mode == PlanMode.raw) {
          id = await core.startRawFlash(
            usbFd: usbFd,
            imageFd: imageFd,
            imageName: picked.name,
          );
        } else {
          final archive = driveIsMultiboot ? null : ventoyArchive;
          id = await core.startMultiboot(
            usbFd: usbFd,
            imageFd: imageFd,
            imageName: picked.name,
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
