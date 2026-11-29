import '../core/core_api.dart';

export '../core/core_api.dart' show PlanMode;

/// How each kind of drive reads at the end of the sentence.
extension PlanModePhrase on PlanMode {
  String get phrase => switch (this) {
    PlanMode.raw => 'a single bootable drive',
    PlanMode.multiboot => 'a multiboot drive',
  };
}

/// The plan as the home screen and the wizard state it:
/// "Put [image] on [drive] as [mode]."
///
/// The image and the kind of drive are the two fields of a plan.json; the
/// core validates them and writes everything else said about the plan. The
/// drive is deliberately not part of any plan: it is only ever chosen by
/// the user on this phone.
class PlanSentence {
  const PlanSentence({
    this.imageName,
    this.driveName,
    this.mode,
    this.resuming = false,
  });

  /// The image to write, or null while none is chosen.
  final String? imageName;

  /// The target drive, or null while none is chosen.
  final String? driveName;

  /// The kind of drive to make, or null while the wizard has not asked.
  final PlanMode? mode;

  /// Whether this plan continues an interrupted flash. Only a raw flash
  /// can be resumed, so the mode is not part of that sentence.
  final bool resuming;

  static const imagePlaceholder = 'an image';
  static const drivePlaceholder = 'a USB drive';
  static const modePlaceholder = 'some kind of drive';

  String get opening => resuming ? 'Resume putting' : 'Put';

  /// The whole sentence as plain text, for screen readers.
  String get spoken {
    final ending = resuming
        ? 'where it stopped'
        : 'as ${mode?.phrase ?? modePlaceholder}';
    return '$opening ${imageName ?? imagePlaceholder} on '
        '${driveName ?? drivePlaceholder} $ending.';
  }
}
