import 'package:flutter/material.dart';

import '../core/core_api.dart';
import '../format.dart';
import '../plan/plan_sentence.dart';
import '../platform/platform_bridge.dart';
import '../state/app_scope.dart';
import '../state/device_controller.dart';
import '../state/download_controller.dart';
import '../state/flash_controller.dart';
import '../theme.dart';
import '../widgets/drive_space.dart';
import '../widgets/notice.dart';
import '../widgets/plan_sentence_view.dart';
import '../widgets/screen_label.dart';
import '../widgets/sentence_token.dart';
import '../widgets/usb_stick.dart';
import 'advisor_screen.dart';
import 'catalog_screen.dart';
import 'plan_sheets.dart';
import 'wizard_screen.dart';

/// The start screen: the plan as a sentence, the drive as an object, and
/// one action to go on.
class HomeScreen extends StatelessWidget {
  const HomeScreen({super.key});

  @override
  Widget build(BuildContext context) {
    final scope = AppScope.of(context);
    final devices = scope.devices;
    final flash = scope.flash;
    final downloads = scope.downloads;
    final plan = scope.plan;

    return ListenableBuilder(
      listenable: Listenable.merge([devices, flash, downloads, plan]),
      builder: (context, _) {
        final interrupted = flash.interrupted;
        final report = devices.report;
        final selected = devices.devices
            .where((device) => device.deviceId == devices.selectedId)
            .firstOrNull;
        final target = devices.writableDevice;
        final library = target == null ? null : report?.multiboot;
        // A raw flash can be resumed; while one waits, the plan is to
        // finish it, whatever mode was chosen before.
        final mode = interrupted != null ? PlanMode.raw : flash.mode;
        // Setting a drive up as a multiboot drive needs the Ventoy file.
        final needsVentoy =
            mode == PlanMode.multiboot && target != null && library == null;
        // The image is a file of the user's own, or a catalog entry,
        // which can only be written once it has been downloaded.
        final wanted = flash.catalogId == null
            ? null
            : downloads.items
                  ?.where((item) => item.id == flash.catalogId)
                  .firstOrNull;
        final imageUri = flash.image?.uri ?? wanted?.downloaded?.uri;
        // What the core makes of the plan; nothing of it applies while an
        // interrupted flash waits to be resumed.
        final preview = interrupted == null ? plan.preview : null;
        final problem = interrupted == null ? plan.problem : null;
        final ventoyOnPhone = downloads.ventoy;
        final ready =
            imageUri != null &&
            target != null &&
            (interrupted != null || preview != null) &&
            !flash.starting &&
            !devices.checking &&
            (!needsVentoy ||
                flash.ventoyArchive != null ||
                ventoyOnPhone != null);

        // The remembered parts of an interrupted flash stand in, outlined,
        // until the user has chosen the image and drive again. So does a
        // catalog image that is not on the phone yet.
        final (imageName, imageState) = switch ((
          flash.image,
          flash.catalogId,
          interrupted,
        )) {
          (final image?, _, _) => (image.name, TokenState.accepted),
          (null, final id?, _) => (
            wanted == null ? id : '${wanted.name} ${wanted.version}',
            wanted?.downloaded == null
                ? TokenState.tentative
                : TokenState.accepted,
          ),
          (null, null, final job?) => (job.imageName, TokenState.tentative),
          (null, null, null) => (null, TokenState.empty),
        };
        final (driveName, driveState) = switch ((
          selected,
          report,
          interrupted,
        )) {
          (final device?, final report?, _) => (
            '${_driveName(device, report)} ${report.capacityRounded}',
            report.blockedReason == null
                ? TokenState.accepted
                : TokenState.refused,
          ),
          (final device?, null, _) => (device.label, TokenState.empty),
          (null, _, final job?) => (
            '${[job.vendor, job.product].where((part) => part.isNotEmpty).join(' ')} '
                '${job.capacityRounded}',
            TokenState.tentative,
          ),
          (null, _, null) => (null, TokenState.empty),
        };

        return Scaffold(
          body: SafeArea(
            bottom: false,
            // Not a lazy list: everything is laid out, so messages about the
            // drive exist for screen readers even when scrolled out of view.
            child: SingleChildScrollView(
              padding: const EdgeInsets.fromLTRB(20, 16, 20, 24),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  Row(
                    children: [
                      const Expanded(child: ScreenLabel('BootPilot')),
                      IconButton(
                        tooltip: 'Laptop boot keys',
                        onPressed: () => Navigator.push(
                          context,
                          MaterialPageRoute<void>(
                            builder: (_) => const AdvisorScreen(),
                          ),
                        ),
                        icon: const Icon(Icons.laptop),
                      ),
                    ],
                  ),
                  const SizedBox(height: 8),
                  PlanSentenceView(
                    sentence: PlanSentence(
                      imageName: imageName,
                      driveName: driveName,
                      mode: mode,
                      resuming: interrupted != null,
                    ),
                    imageState: imageState,
                    driveState: driveState,
                    onImageTap: () => showImageSheet(context),
                    onDriveTap: () => showDriveSheet(context),
                    onModeTap: () => showModeSheet(context),
                  ),
                  if (imageName == null) ...[
                    const SizedBox(height: 8),
                    Align(
                      alignment: Alignment.centerLeft,
                      child: TextButton.icon(
                        onPressed: () => Navigator.push(
                          context,
                          MaterialPageRoute<void>(
                            builder: (_) => const WizardScreen(),
                          ),
                        ),
                        icon: const Icon(Icons.help_outline),
                        label: const Text('Help me choose'),
                      ),
                    ),
                  ],
                  // What the plan does, in the core's words.
                  if (preview != null) ...[
                    const SizedBox(height: 16),
                    Text(
                      preview.summary,
                      key: const ValueKey('plan-summary'),
                      style: Theme.of(context).textTheme.bodyLarge?.copyWith(
                        color: Theme.of(context).colorScheme.onSurfaceVariant,
                      ),
                    ),
                    for (final warning in preview.warnings) ...[
                      const SizedBox(height: 12),
                      Notice(
                        tone: NoticeTone.warning,
                        icon: Icons.warning_amber,
                        body: warning,
                      ),
                    ],
                  ],
                  if (problem != null) ...[
                    const SizedBox(height: 16),
                    Notice(
                      tone: NoticeTone.warning,
                      icon: Icons.warning_amber,
                      title: problem.detail,
                      body: problem.hint,
                    ),
                  ],
                  if (wanted != null &&
                      wanted.downloaded == null &&
                      interrupted == null &&
                      !(downloads.busy &&
                          downloads.activeEntryId == wanted.id)) ...[
                    const SizedBox(height: 16),
                    _ImageNeeded(item: wanted, downloads: downloads),
                  ],
                  if (needsVentoy) ...[
                    const SizedBox(height: 16),
                    _VentoyNeeded(
                      flash: flash,
                      downloads: downloads,
                      holdsImages:
                          report?.multibootUnsupported != null ||
                          report?.libraryProblem != null,
                    ),
                  ],
                  // A download in progress, or one that failed, is shown
                  // here too; a finished one is found in the catalog.
                  if (downloads.downloadId != null &&
                      !downloads.ventoyActive &&
                      (downloads.busy ||
                          downloads.event?.state == DownloadState.failed)) ...[
                    const SizedBox(height: 16),
                    DownloadStatus(downloads: downloads),
                  ],
                  if (interrupted != null) ...[
                    const SizedBox(height: 16),
                    Notice(
                      tone: NoticeTone.neutral,
                      icon: Icons.restore,
                      title:
                          '${formatBytes(interrupted.writtenBytes)} of '
                          '${formatBytes(interrupted.imageBytes)} is safely on the drive',
                      body:
                          '${interrupted.error?.hint ?? 'Reconnect the drive to continue.'} '
                          'Choose the same image and the same drive to resume.',
                    ),
                  ],
                  ..._driveNotices(devices),
                  if (flash.failure != null) ...[
                    const SizedBox(height: 12),
                    Notice.failure(flash.failure!),
                  ],
                  const SizedBox(height: 32),
                  Center(
                    child: ConstrainedBox(
                      constraints: const BoxConstraints(maxWidth: 300),
                      child: UsbStick(
                        plugged: devices.devices.isNotEmpty,
                        refused: report?.blockedReason != null,
                        semanticLabel: _stickSemantics(devices, selected),
                        onTap: () => showDriveSheet(context),
                        child: _StickBody(devices: devices, selected: selected),
                      ),
                    ),
                  ),
                  if (library != null) ...[
                    const SizedBox(height: 24),
                    _LibraryList(
                      library: library,
                      busy: devices.checking,
                      progress: devices.checkProgress?.message,
                      onDelete: (name) => devices.deleteImage(target!, name),
                      onMove: () => devices.moveImages(target!),
                    ),
                  ],
                ],
              ),
            ),
          ),
          bottomNavigationBar: SafeArea(
            key: const ValueKey('primary-action'),
            minimum: const EdgeInsets.fromLTRB(20, 8, 20, 16),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                if (interrupted != null)
                  TextButton(
                    onPressed: flash.discardInterrupted,
                    child: const Text('Discard this flash'),
                  ),
                FilledButton.icon(
                  onPressed: ready
                      ? () => flash.start(
                          target.deviceId,
                          resumeUri: imageUri,
                          withVentoyFile: needsVentoy,
                          nextSteps: preview?.nextSteps ?? const [],
                        )
                      : null,
                  icon: flash.starting
                      ? const SizedBox.square(
                          dimension: 18,
                          child: CircularProgressIndicator(strokeWidth: 2),
                        )
                      : Icon(
                          interrupted != null
                              ? Icons.play_arrow
                              : Icons.arrow_forward,
                        ),
                  label: Text(
                    interrupted != null
                        ? 'Resume'
                        // The core says whether the plan erases the drive.
                        : preview?.erasesDrive == false
                        ? 'Add to drive'
                        : 'Continue',
                  ),
                ),
              ],
            ),
          ),
        );
      },
    );
  }

  /// The drive's name as it reports it, falling back to what Android knows.
  static String _driveName(UsbDeviceInfo device, DeviceReport report) {
    final own = [
      report.vendor,
      report.product,
    ].where((part) => part.trim().isNotEmpty).join(' ');
    return own.isEmpty ? device.label : own;
  }

  static String _stickSemantics(
    DeviceController devices,
    UsbDeviceInfo? selected,
  ) {
    final report = devices.report;
    if (devices.hostSupported == false) {
      return 'USB drive: this phone cannot write USB drives';
    }
    if (devices.devices.isEmpty) return 'USB drive: none connected';
    if (selected == null) {
      final count = devices.devices.length;
      return count == 1
          ? 'USB drive: ${devices.devices.single.label}, connected, not checked yet'
          : 'USB drives: $count connected, none chosen';
    }
    if (devices.checking) {
      final progress = devices.checkProgress?.message;
      return 'USB drive: ${selected.label}, checking the drive'
          '${progress == null ? '' : ', $progress'}';
    }
    if (report == null) {
      return 'USB drive: ${selected.label}, could not be read';
    }
    final verdict = report.blockedReason == null
        ? 'can be written'
        : 'cannot be used';
    return 'USB drive: ${_driveName(selected, report)}, ${report.capacityRounded}, $verdict';
  }

  /// What is said below the stick about the chosen drive.
  static List<Widget> _driveNotices(DeviceController devices) {
    final report = devices.report;
    return [
      if (devices.hostSupported == false) ...[
        const SizedBox(height: 12),
        const Notice(
          tone: NoticeTone.error,
          icon: Icons.usb_off,
          title: 'This phone cannot write USB drives',
          body:
              'It does not support USB host mode (OTG), which is needed to '
              'talk to a drive. Nothing can be flashed from this phone.',
        ),
      ],
      if (devices.failure != null) ...[
        const SizedBox(height: 12),
        Notice.failure(devices.failure!),
      ],
      if (report?.blockedReason != null) ...[
        const SizedBox(height: 12),
        Notice(
          tone: NoticeTone.error,
          icon: Icons.block,
          title: 'This drive cannot be used',
          body: report!.blockedReason!,
        ),
      ],
      if (report?.multibootUnsupported != null) ...[
        const SizedBox(height: 12),
        Notice(
          tone: NoticeTone.warning,
          icon: Icons.warning_amber,
          title: 'Not supported yet',
          body:
              '${report!.multibootUnsupported!} Flashing it or setting it '
              'up again would erase every image on it.',
        ),
      ],
      if (report?.libraryProblem != null) ...[
        const SizedBox(height: 12),
        Notice(
          tone: NoticeTone.warning,
          icon: Icons.warning_amber,
          title: 'The images on this multiboot drive cannot be read',
          body:
              '${report!.libraryProblem!}. Setting the drive up again would '
              'erase it.',
        ),
      ],
      if (report != null && report.blockedReason == null)
        for (final warning in report.warnings) ...[
          const SizedBox(height: 12),
          Notice(
            tone: NoticeTone.warning,
            icon: Icons.warning_amber,
            body: warning,
          ),
        ],
    ];
  }
}

/// What is written on the stick's body.
class _StickBody extends StatelessWidget {
  const _StickBody({required this.devices, required this.selected});

  final DeviceController devices;
  final UsbDeviceInfo? selected;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    final muted = theme.textTheme.bodyMedium?.copyWith(
      color: scheme.onSurfaceVariant,
    );
    final name = theme.textTheme.titleLarge;
    final report = devices.report;
    final selected = this.selected;

    final List<Widget> lines;
    if (devices.devices.isEmpty) {
      lines = [
        Text(
          devices.hostSupported == null
              ? 'Looking for drives'
              : 'No drive connected',
          style: name?.copyWith(color: scheme.onSurfaceVariant),
        ),
        const SizedBox(height: 8),
        if (devices.hostSupported == true)
          Text(
            'Plug in a flash drive with an OTG adapter, or a USB-C drive.',
            style: muted,
          ),
      ];
    } else if (selected == null) {
      final count = devices.devices.length;
      lines = [
        Text(
          count == 1 ? devices.devices.single.label : '$count drives connected',
          style: name,
        ),
        const SizedBox(height: 8),
        if (count == 1)
          Text(
            'USB ID ${devices.devices.single.usbId}',
            style: factStyle(context),
          ),
        const SizedBox(height: 16),
        Text(
          count == 1 ? 'Tap to check this drive' : 'Tap to choose one',
          style: theme.textTheme.labelLarge?.copyWith(color: scheme.primary),
        ),
      ];
    } else if (report == null) {
      lines = [
        Text(selected.label, style: name),
        const SizedBox(height: 8),
        Text('USB ID ${selected.usbId}', style: factStyle(context)),
        const SizedBox(height: 16),
        if (devices.checking) ...[
          const SizedBox.square(
            dimension: 24,
            child: CircularProgressIndicator(strokeWidth: 3),
          ),
          const SizedBox(height: 12),
          Text('Checking drive', style: muted),
          if (devices.checkProgress != null)
            Text(devices.checkProgress!.message, style: factStyle(context)),
        ] else
          Text(
            'Tap to try again',
            style: theme.textTheme.labelLarge?.copyWith(color: scheme.primary),
          ),
      ];
    } else {
      final writable = report.blockedReason == null;
      lines = [
        Text(reported(report.vendor), style: muted),
        Text(reported(report.product), style: name),
        const SizedBox(height: 12),
        Text(report.capacityRounded, style: theme.textTheme.headlineMedium),
        const SizedBox(height: 4),
        Text('${report.capacityExact} bytes', style: factStyle(context)),
        Text('${report.blockSize}-byte sectors', style: factStyle(context)),
        Text(
          report.removable ? 'removable' : 'not removable',
          style: factStyle(context),
        ),
        const SizedBox(height: 16),
        Text(
          writable ? 'Can be written' : 'Refused',
          style: theme.textTheme.labelLarge?.copyWith(
            color: writable ? scheme.primary : scheme.error,
          ),
        ),
        if (writable)
          Text(
            report.multiboot == null
                ? 'Nothing is erased until you confirm.'
                : 'A multiboot drive. Adding an image erases nothing.',
            style: muted,
          ),
      ];
    }

    return ConstrainedBox(
      constraints: const BoxConstraints(
        minHeight: 200,
        minWidth: double.infinity,
      ),
      child: Column(
        mainAxisAlignment: MainAxisAlignment.center,
        crossAxisAlignment: CrossAxisAlignment.start,
        children: lines,
      ),
    );
  }
}

/// Shown when the image of the plan is a catalog entry that is not on the
/// phone yet: says so and offers to download it.
class _ImageNeeded extends StatelessWidget {
  const _ImageNeeded({required this.item, required this.downloads});

  final CatalogItem item;
  final DownloadController downloads;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final title = '${item.name} ${item.version}';
    final size = item.sizeBytes;
    final partial = item.partialBytes;

    return Container(
      padding: const EdgeInsets.all(16),
      decoration: BoxDecoration(
        color: theme.colorScheme.surfaceContainerHigh,
        borderRadius: BorderRadius.circular(16),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Text(
            '$title is not on this phone yet',
            style: theme.textTheme.titleSmall,
          ),
          const SizedBox(height: 4),
          Text(
            item.capturePage == null
                ? 'It is downloaded from its publisher and checked against '
                      'the SHA-256 the publisher lists.'
                : 'Microsoft hands out the download on its own page. Choose '
                      'the edition and language there; the file is checked '
                      'against the SHA-256 values Microsoft lists.',
            style: theme.textTheme.bodyMedium,
          ),
          const SizedBox(height: 8),
          Text(switch ((partial, size)) {
            (final partial?, final size?) =>
              '${formatBytes(partial)} of ${formatBytes(size)} on this phone',
            (_, final size?) => formatBytes(size),
            _ => 'size depends on the language',
          }, style: factStyle(context)),
          const SizedBox(height: 12),
          // No icon: the label wraps at large text sizes.
          FilledButton.tonal(
            onPressed: downloads.busy ? null : () => downloads.download(item),
            child: Text(switch ((item.capturePage, partial)) {
              (_?, _) => 'Get $title from Microsoft',
              (_, _?) => 'Continue downloading $title',
              _ => 'Download $title',
            }),
          ),
        ],
      ),
    );
  }
}

/// Shown when the plan is a multiboot drive and the chosen drive is not one
/// that images can be added to: asks for the Ventoy release file the drive
/// will be set up with.
class _VentoyNeeded extends StatelessWidget {
  const _VentoyNeeded({
    required this.flash,
    required this.downloads,
    required this.holdsImages,
  });

  final FlashController flash;
  final DownloadController downloads;

  /// Whether the drive already is a multiboot drive, of a kind whose images
  /// cannot be managed here. Setting it up would lose them.
  final bool holdsImages;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    final release = flash.core.ventoyRelease();
    final chosen = flash.ventoyArchive;
    final onPhone = downloads.ventoy;

    return Container(
      padding: const EdgeInsets.all(16),
      decoration: BoxDecoration(
        color: scheme.surfaceContainerHigh,
        borderRadius: BorderRadius.circular(16),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Text(
            holdsImages
                ? 'Starting this drive over needs Ventoy ${release.version}'
                : 'This drive needs Ventoy ${release.version}',
            style: theme.textTheme.titleSmall,
          ),
          const SizedBox(height: 4),
          Text(
            holdsImages
                ? 'Images cannot be added to this drive as it is. Setting it '
                      'up again erases every image on it. That needs the '
                      'file below, from Ventoy\'s releases page on GitHub. '
                      'It is checked before it is used.'
                : 'Setting the drive up needs the file below, from '
                      'Ventoy\'s releases page on GitHub. It is checked '
                      'before it is used. Setting the drive up erases '
                      'everything on it; your own files can be copied onto '
                      'it afterwards.',
            style: theme.textTheme.bodyMedium,
          ),
          const SizedBox(height: 8),
          Text(release.fileName, style: factStyle(context)),
          const SizedBox(height: 12),
          if (downloads.ventoyActive) ...[
            DownloadStatus(downloads: downloads),
            const SizedBox(height: 12),
          ],
          if (chosen == null && onPhone != null)
            Row(
              children: [
                Icon(Icons.verified_outlined, color: scheme.primary),
                const SizedBox(width: 8),
                Expanded(
                  child: Text(
                    'Downloaded and verified. It is on this phone.',
                    style: theme.textTheme.bodyMedium,
                  ),
                ),
              ],
            )
          else if (chosen == null)
            FilledButton.tonalIcon(
              onPressed: downloads.busy ? null : downloads.downloadVentoy,
              icon: const Icon(Icons.download),
              label: Text('Download Ventoy ${release.version}'),
            ),
          const SizedBox(height: 4),
          TextButton.icon(
            onPressed: flash.pickVentoyArchive,
            icon: Icon(chosen == null ? Icons.folder_open : Icons.check),
            label: Text(
              chosen == null
                  ? 'Choose the Ventoy file'
                  : 'Chosen: ${chosen.name}',
            ),
          ),
        ],
      ),
    );
  }
}

/// What is on a multiboot drive: how its space divides, the images in its
/// images folder with a way to delete each, and the images outside the
/// folder with the offer to move them in.
class _LibraryList extends StatelessWidget {
  const _LibraryList({
    required this.library,
    required this.busy,
    required this.progress,
    required this.onDelete,
    required this.onMove,
  });

  final Library library;
  final bool busy;

  /// How far the check of the drive has come that precedes a change,
  /// while one is under way.
  final String? progress;
  final void Function(String name) onDelete;
  final VoidCallback onMove;

  Future<void> _confirmDelete(BuildContext context, String name) async {
    final delete = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: const Text('Delete this image?'),
        content: Text(
          '$name will be removed from the ${library.folder} folder of the '
          'drive. Nothing else on the drive changes.',
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(context, false),
            child: const Text('Keep'),
          ),
          FilledButton(
            onPressed: () => Navigator.pop(context, true),
            child: const Text('Delete'),
          ),
        ],
      ),
    );
    if (delete == true) onDelete(name);
  }

  Future<void> _confirmMove(BuildContext context) async {
    final move = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: Text('Move into the ${library.folder} folder?'),
        content: SingleChildScrollView(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              for (final image in library.loose) Text(image.name),
              const SizedBox(height: 12),
              const Text(
                'The files are renamed on the drive, not copied. From then '
                'on the boot menu lists only what is in the folder.',
              ),
            ],
          ),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(context, false),
            child: const Text('Leave them'),
          ),
          FilledButton(
            onPressed: () => Navigator.pop(context, true),
            child: const Text('Move'),
          ),
        ],
      ),
    );
    if (move == true) onMove();
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    final images = library.images;
    final loose = library.loose;
    final muted = theme.textTheme.bodyMedium?.copyWith(
      color: scheme.onSurfaceVariant,
    );

    Widget row(LibraryItem image, {Widget? action}) => Row(
      children: [
        Expanded(
          child: Padding(
            padding: const EdgeInsets.symmetric(vertical: 8),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(image.name, style: theme.textTheme.bodyLarge),
                Text(formatBytes(image.bytes), style: factStyle(context)),
              ],
            ),
          ),
        ),
        ?action,
      ],
    );

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Semantics(
          header: true,
          child: Text('On this drive', style: theme.textTheme.titleLarge),
        ),
        const SizedBox(height: 4),
        Text(
          '${formatBytes(library.freeBytes)} free of '
          '${formatBytes(library.totalBytes)}',
          style: factStyle(context),
        ),
        const SizedBox(height: 12),
        DriveSpace(library: library),
        if (busy) ...[
          const SizedBox(height: 16),
          Semantics(
            liveRegion: true,
            container: true,
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                Text('Checking drive', style: theme.textTheme.labelLarge),
                if (progress != null)
                  Text(progress!, style: factStyle(context)),
                const SizedBox(height: 8),
                const LinearProgressIndicator(),
              ],
            ),
          ),
        ],
        if (library.damage != null) ...[
          const SizedBox(height: 16),
          Notice(
            tone: NoticeTone.error,
            icon: Icons.report_problem_outlined,
            title: 'Nothing on this drive can be changed as it is',
            body: library.damage!,
          ),
        ],
        if (library.settingsProblem != null) ...[
          const SizedBox(height: 16),
          Notice(
            tone: NoticeTone.warning,
            icon: Icons.warning_amber,
            title: 'No image can be added to this drive as it is',
            body: library.settingsProblem!,
          ),
        ],
        const SizedBox(height: 20),
        Semantics(
          header: true,
          child: Text(
            'Images in the ${library.folder} folder',
            style: theme.textTheme.titleMedium,
          ),
        ),
        const SizedBox(height: 4),
        Text(
          'The boot menu lists these. Everything outside the folder is '
          'yours: BootPilot does not change or delete it.',
          style: muted,
        ),
        if (images.isEmpty)
          Padding(
            padding: const EdgeInsets.symmetric(vertical: 12),
            child: Text('No images yet.', style: muted),
          ),
        for (final image in images)
          row(
            image,
            action: IconButton(
              tooltip: 'Delete ${image.name}',
              onPressed: busy
                  ? null
                  : () => _confirmDelete(context, image.name),
              icon: const Icon(Icons.delete_outline),
            ),
          ),
        if (loose.isNotEmpty) ...[
          const SizedBox(height: 20),
          Semantics(
            header: true,
            child: Text(
              'Images outside the folder',
              style: theme.textTheme.titleMedium,
            ),
          ),
          for (final image in loose) row(image),
          if (library.looseNotice != null) ...[
            const SizedBox(height: 8),
            Notice(
              tone: NoticeTone.neutral,
              icon: Icons.drive_file_move_outline,
              body: library.looseNotice!,
            ),
          ],
          const SizedBox(height: 8),
          FilledButton.tonal(
            key: const ValueKey('move-images'),
            onPressed: busy ? null : () => _confirmMove(context),
            child: Text(
              loose.length == 1
                  ? 'Move it into the ${library.folder} folder'
                  : 'Move them into the ${library.folder} folder',
            ),
          ),
        ],
      ],
    );
  }
}
