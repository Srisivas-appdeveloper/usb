import 'package:flutter/foundation.dart';

import '../core/core_api.dart';
import 'device_controller.dart';
import 'download_controller.dart';
import 'failure.dart';
import 'flash_controller.dart';

/// Keeps the core's verdict on the plan the sentence states.
///
/// Whenever the image, the kind of drive or the drive changes, the plan is
/// written out as plan.json and validated by the core. What comes back is
/// either a [preview], whose summary and warnings the home screen shows as
/// they are, or the [problem] the core has with the plan.
class PlanController extends ChangeNotifier {
  PlanController({
    required this.core,
    required this.flash,
    required this.devices,
    required this.downloads,
  }) {
    _inputs = Listenable.merge([flash, devices, downloads]);
    _inputs.addListener(_changed);
  }

  final CoreApi core;
  final FlashController flash;
  final DeviceController devices;
  final DownloadController downloads;
  late final Listenable _inputs;

  /// The validated plan, or null while there is none or it is refused.
  PlanPreview? preview;

  /// Why the core refuses the plan.
  AppFailure? problem;

  String? _checked;
  int _run = 0;

  void _changed() {
    final image = flash.image;
    final catalogId = flash.catalogId;
    final report = devices.report;
    final drive = report != null && report.blockedReason == null
        ? report
        : null;
    final library = drive?.multiboot;
    final onPhone = downloads.items
        ?.where((item) => item.id == catalogId)
        .firstOrNull
        ?.downloaded;

    // An interrupted flash is resumed as it was; there is no new plan.
    final planned =
        flash.interrupted == null && (image != null || catalogId != null);
    final key = planned
        ? [
            catalogId,
            image?.name,
            image?.sizeBytes,
            flash.mode,
            drive?.vendor,
            drive?.product,
            drive?.capacityBytes,
            library?.images.length,
            library?.loose.length,
            library?.roomBytes,
            drive?.multibootUnsupported,
            drive?.libraryProblem,
            onPhone?.bytes,
          ].join('|')
        : null;
    if (key == _checked) return;
    _checked = key;
    final run = ++_run;

    if (!planned) {
      preview = null;
      problem = null;
      notifyListeners();
      return;
    }
    final name = [
      drive?.vendor ?? '',
      drive?.product ?? '',
    ].where((part) => part.trim().isNotEmpty).join(' ');
    final context = PlanContext(
      ownFileName: image?.name,
      ownFileBytes: image?.sizeBytes,
      drive: drive == null
          ? null
          : PlanDrive(
              name:
                  '${name.isEmpty ? 'The drive' : name} '
                  '${drive.capacityRounded}',
              capacityBytes: drive.capacityBytes,
              multibootImages: library?.images.length,
              multibootLooseImages: library?.loose.length ?? 0,
              multibootRoomBytes: library?.roomBytes,
              multibootUnmanaged:
                  drive.multibootUnsupported != null ||
                  drive.libraryProblem != null,
            ),
    );
    () async {
      PlanPreview? next;
      AppFailure? refusal;
      try {
        final json = await core.makePlan(
          catalogId: catalogId,
          mode: flash.mode,
        );
        next = await core.validatePlan(json, context);
      } catch (error) {
        refusal = AppFailure.from(error);
      }
      // A newer change has started its own check.
      if (run != _run) return;
      preview = next;
      problem = refusal;
      notifyListeners();
    }();
  }

  @override
  void dispose() {
    _run++;
    _inputs.removeListener(_changed);
    super.dispose();
  }
}
