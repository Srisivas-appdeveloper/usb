/// How the image ends up on the drive. Mirrors the `mode` field of the
/// spec's plan.json.
enum PlanMode {
  /// The image is written over the whole drive.
  raw('a single bootable drive'),

  /// The drive is a Ventoy drive and the image is one file on it.
  multiboot('a multiboot drive');

  const PlanMode(this.phrase);

  /// The mode as it reads at the end of the sentence.
  final String phrase;
}

/// The plan as the home screen states it:
/// "Put [image] on [drive] as [mode]."
///
/// This is the one place the plan's parts come together, so a later source
/// of plans (the validated plan.json of the spec) fills the same slots. The
/// drive is deliberately not part of any plan a model may produce: it is
/// only ever chosen by the user on this phone.
class PlanSentence {
  const PlanSentence({
    this.imageName,
    this.driveName,
    this.mode = PlanMode.raw,
    this.resuming = false,
  });

  /// The image to write, or null while none is chosen.
  final String? imageName;

  /// The target drive, or null while none is chosen.
  final String? driveName;

  final PlanMode mode;

  /// Whether this plan continues an interrupted flash. Only a raw flash
  /// can be resumed, so the mode is not part of that sentence.
  final bool resuming;

  static const imagePlaceholder = 'an image';
  static const drivePlaceholder = 'a USB drive';

  String get opening => resuming ? 'Resume putting' : 'Put';

  /// The whole sentence as plain text, for screen readers.
  String get spoken {
    final ending = resuming ? 'where it stopped' : 'as ${mode.phrase}';
    return '$opening ${imageName ?? imagePlaceholder} on '
        '${driveName ?? drivePlaceholder} $ending.';
  }
}
