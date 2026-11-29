import 'package:flutter/material.dart';

import '../format.dart';
import '../plan/plan_sentence.dart';
import '../state/app_scope.dart';
import '../theme.dart';
import '../widgets/drive_space.dart';
import '../widgets/notice.dart';
import 'catalog_screen.dart';
import 'wizard_screen.dart';

/// Opens the sheet for the image part of the plan.
Future<void> showImageSheet(BuildContext context) =>
    _showSheet(context, const _ImageSheet());

/// Opens the sheet for the kind of drive to make.
Future<void> showModeSheet(BuildContext context) =>
    _showSheet(context, const _ModeSheet());

/// Opens the sheet for the drive part of the plan.
Future<void> showDriveSheet(BuildContext context) =>
    _showSheet(context, const _DriveSheet());

Future<void> _showSheet(BuildContext context, Widget sheet) {
  return showModalBottomSheet<void>(
    context: context,
    isScrollControlled: true,
    useSafeArea: true,
    builder: (context) => SafeArea(
      child: SingleChildScrollView(
        padding: const EdgeInsets.fromLTRB(20, 0, 20, 20),
        child: sheet,
      ),
    ),
  );
}

class _SheetTitle extends StatelessWidget {
  const _SheetTitle(this.text);

  final String text;

  @override
  Widget build(BuildContext context) {
    return Padding(
      padding: const EdgeInsets.only(bottom: 16),
      child: Semantics(
        header: true,
        child: Text(text, style: Theme.of(context).textTheme.headlineSmall),
      ),
    );
  }
}

class _ImageSheet extends StatelessWidget {
  const _ImageSheet();

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final flash = AppScope.of(context).flash;
    final image = flash.image;
    final size = image?.sizeBytes;

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        const _SheetTitle('Which image?'),
        if (image != null) ...[
          Text(image.name, style: theme.textTheme.titleMedium),
          const SizedBox(height: 4),
          Text(
            size == null ? 'size not reported' : formatBytes(size),
            style: factStyle(context),
          ),
          const SizedBox(height: 16),
        ],
        Text(
          'Download one from the catalog, or choose a hybrid ISO or disk '
          'image that is stored on this phone already.',
          style: theme.textTheme.bodyMedium?.copyWith(
            color: theme.colorScheme.onSurfaceVariant,
          ),
        ),
        const SizedBox(height: 20),
        FilledButton.icon(
          onPressed: () {
            final navigator = Navigator.of(context);
            navigator.pop();
            navigator.push(
              MaterialPageRoute<void>(builder: (_) => const CatalogScreen()),
            );
          },
          icon: const Icon(Icons.download),
          label: const Text('Download an image'),
        ),
        const SizedBox(height: 8),
        OutlinedButton.icon(
          onPressed: () {
            Navigator.pop(context);
            flash.pickImage();
          },
          icon: const Icon(Icons.folder_open),
          label: Text(image == null ? 'Choose a file' : 'Choose another file'),
        ),
        const SizedBox(height: 8),
        TextButton.icon(
          onPressed: () {
            final navigator = Navigator.of(context);
            navigator.pop();
            navigator.push(
              MaterialPageRoute<void>(builder: (_) => const WizardScreen()),
            );
          },
          icon: const Icon(Icons.help_outline),
          label: const Text('Help me choose'),
        ),
      ],
    );
  }
}

class _DriveSheet extends StatelessWidget {
  const _DriveSheet();

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    final devices = AppScope.of(context).devices;

    // The list follows drives being plugged in and pulled out while the
    // sheet is open.
    return ListenableBuilder(
      listenable: devices,
      builder: (context, _) {
        final library = devices.writableDevice == null
            ? null
            : devices.report?.multiboot;
        return Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            const _SheetTitle('Which drive?'),
            if (devices.hostSupported == false)
              const Notice(
                tone: NoticeTone.error,
                icon: Icons.usb_off,
                title: 'This phone cannot write USB drives',
                body:
                    'It does not support USB host mode (OTG), which is needed to '
                    'talk to a drive.',
              )
            else if (devices.devices.isEmpty)
              const Notice(
                tone: NoticeTone.neutral,
                icon: Icons.usb,
                title: 'No USB drive connected',
                body:
                    'Plug in a flash drive with a USB OTG adapter, or a USB-C drive directly.',
              )
            else ...[
              for (final device in devices.devices)
                Padding(
                  padding: const EdgeInsets.only(bottom: 8),
                  child: Material(
                    color: scheme.surfaceContainerHigh,
                    borderRadius: BorderRadius.circular(16),
                    clipBehavior: Clip.antiAlias,
                    child: ListTile(
                      minTileHeight: 64,
                      leading: const Icon(Icons.usb),
                      title: Text(device.label),
                      subtitle: Text(
                        'USB ID ${device.usbId}',
                        style: factStyle(context),
                      ),
                      trailing: devices.selectedId == device.deviceId
                          ? Icon(
                              Icons.check,
                              color: scheme.primary,
                              semanticLabel: 'Chosen',
                            )
                          : null,
                      onTap: () {
                        Navigator.pop(context);
                        devices.check(device);
                      },
                    ),
                  ),
                ),
              const SizedBox(height: 4),
              Text(
                'Choosing a drive asks Android for access and reads what the '
                'drive says about itself. Nothing is written.',
                style: theme.textTheme.bodyMedium?.copyWith(
                  color: scheme.onSurfaceVariant,
                ),
              ),
            ],
            if (library != null) ...[
              const SizedBox(height: 20),
              Semantics(
                header: true,
                child: Text(
                  'Space on the chosen drive',
                  style: theme.textTheme.titleMedium,
                ),
              ),
              const SizedBox(height: 12),
              DriveSpace(library: library),
            ],
            const SizedBox(height: 16),
            OutlinedButton.icon(
              onPressed: devices.refresh,
              icon: const Icon(Icons.refresh),
              label: const Text('Look again'),
            ),
          ],
        );
      },
    );
  }
}

class _ModeSheet extends StatelessWidget {
  const _ModeSheet();

  static const _explanations = {
    PlanMode.raw:
        'The image is written over the whole drive, which then boots that '
        'one system. For Linux installers and other hybrid images.',
    PlanMode.multiboot:
        'The drive is erased and set up once with Ventoy. Images then go '
        'into one folder on it as files, and you pick one when the '
        'computer starts. The rest of the drive is free for your own '
        'files, copied on afterwards. Needed for Windows ISOs.',
  };

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    final flash = AppScope.of(context).flash;

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        const _SheetTitle('What kind of drive?'),
        for (final mode in PlanMode.values)
          Padding(
            padding: const EdgeInsets.only(bottom: 8),
            child: Material(
              color: scheme.surfaceContainerHigh,
              borderRadius: BorderRadius.circular(16),
              clipBehavior: Clip.antiAlias,
              child: ListTile(
                minTileHeight: 64,
                contentPadding: const EdgeInsets.fromLTRB(16, 8, 16, 8),
                title: Text(
                  // Capitalised: here the phrase starts a line.
                  '${mode.phrase[0].toUpperCase()}${mode.phrase.substring(1)}',
                  style: theme.textTheme.titleMedium,
                ),
                subtitle: Padding(
                  padding: const EdgeInsets.only(top: 4),
                  child: Text(_explanations[mode]!),
                ),
                trailing: flash.mode == mode
                    ? Icon(
                        Icons.check,
                        color: scheme.primary,
                        semanticLabel: 'Chosen',
                      )
                    : null,
                onTap: () {
                  flash.setMode(mode);
                  Navigator.pop(context);
                },
              ),
            ),
          ),
      ],
    );
  }
}
