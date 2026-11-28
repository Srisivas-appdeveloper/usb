import 'package:flutter/material.dart';

import '../core/core_api.dart';
import '../format.dart';
import '../platform/platform_bridge.dart';
import '../state/app_scope.dart';
import '../state/device_controller.dart';
import '../state/flash_controller.dart';
import '../widgets/detail_rows.dart';
import '../widgets/notice.dart';

/// The start screen: choose an image, choose and check a drive, continue.
class DeviceScreen extends StatelessWidget {
  const DeviceScreen({super.key});

  @override
  Widget build(BuildContext context) {
    final scope = AppScope.of(context);
    final devices = scope.devices;
    final flash = scope.flash;

    return ListenableBuilder(
      listenable: Listenable.merge([devices, flash]),
      builder: (context, _) {
        final target = devices.writableDevice;
        final ready = flash.image != null && target != null && !flash.starting;
        final resuming = flash.interrupted != null;

        return Scaffold(
          appBar: AppBar(title: const Text('BootPilot')),
          body: SafeArea(
            bottom: false,
            child: ListView(
              padding: const EdgeInsets.fromLTRB(16, 8, 16, 24),
              children: [
                if (flash.interrupted != null) ...[
                  _InterruptedCard(
                    job: flash.interrupted!,
                    onDiscard: flash.discardInterrupted,
                  ),
                  const SizedBox(height: 24),
                ],
                const _SectionTitle('Image'),
                _ImageCard(flash: flash),
                const SizedBox(height: 24),
                Row(
                  children: [
                    const Expanded(child: _SectionTitle('USB drive')),
                    IconButton(
                      tooltip: 'Look for drives again',
                      onPressed: devices.refresh,
                      icon: const Icon(Icons.refresh),
                    ),
                  ],
                ),
                _DriveSection(devices: devices),
                if (flash.failure != null) ...[
                  const SizedBox(height: 24),
                  Notice.failure(flash.failure!),
                ],
              ],
            ),
          ),
          bottomNavigationBar: SafeArea(
            key: const ValueKey('primary-action'),
            minimum: const EdgeInsets.fromLTRB(16, 8, 16, 16),
            child: FilledButton.icon(
              onPressed: ready ? () => flash.start(target.deviceId) : null,
              icon: flash.starting
                  ? const SizedBox.square(
                      dimension: 18,
                      child: CircularProgressIndicator(strokeWidth: 2),
                    )
                  : Icon(resuming ? Icons.play_arrow : Icons.arrow_forward),
              label: Text(resuming ? 'Resume flash' : 'Continue'),
            ),
          ),
        );
      },
    );
  }
}

class _SectionTitle extends StatelessWidget {
  const _SectionTitle(this.text);

  final String text;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return Padding(
      padding: const EdgeInsets.only(left: 4, bottom: 8),
      child: Text(
        text,
        style: theme.textTheme.titleMedium?.copyWith(
          color: theme.colorScheme.primary,
        ),
      ),
    );
  }
}

class _InterruptedCard extends StatelessWidget {
  const _InterruptedCard({required this.job, required this.onDiscard});

  final InterruptedJob job;
  final VoidCallback onDiscard;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final drive = [
      job.vendor,
      job.product,
    ].where((part) => part.isNotEmpty).join(' ');
    return Card(
      color: theme.colorScheme.secondaryContainer,
      child: Padding(
        padding: const EdgeInsets.fromLTRB(16, 16, 8, 8),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text('A flash was interrupted', style: theme.textTheme.titleMedium),
            const SizedBox(height: 8),
            Text(
              '${job.imageName} to $drive (${job.capacityRounded}). '
              '${formatBytes(job.writtenBytes)} of ${formatBytes(job.imageBytes)} is safely on the drive.',
            ),
            const SizedBox(height: 8),
            Text(
              job.error?.hint ?? 'Reconnect the drive to continue.',
              style: theme.textTheme.bodyMedium,
            ),
            const SizedBox(height: 4),
            const Text(
              'To resume, choose the same image and check the same drive.',
            ),
            Align(
              alignment: Alignment.centerRight,
              child: TextButton(
                onPressed: onDiscard,
                child: const Text('Discard'),
              ),
            ),
          ],
        ),
      ),
    );
  }
}

class _ImageCard extends StatelessWidget {
  const _ImageCard({required this.flash});

  final FlashController flash;

  @override
  Widget build(BuildContext context) {
    final image = flash.image;
    final size = image?.sizeBytes;
    return Card(
      child: ListTile(
        contentPadding: const EdgeInsets.fromLTRB(16, 8, 12, 8),
        leading: const Icon(Icons.album_outlined),
        title: Text(image?.name ?? 'No image chosen'),
        subtitle: Text(
          image == null
              ? 'A hybrid ISO or disk image stored on this phone'
              : size == null
              ? 'Size not reported'
              : formatBytes(size),
        ),
        trailing: FilledButton.tonal(
          onPressed: flash.pickImage,
          child: Text(image == null ? 'Browse' : 'Change'),
        ),
      ),
    );
  }
}

class _DriveSection extends StatelessWidget {
  const _DriveSection({required this.devices});

  final DeviceController devices;

  @override
  Widget build(BuildContext context) {
    if (devices.hostSupported == null && devices.failure == null) {
      return const Padding(
        padding: EdgeInsets.all(24),
        child: Center(child: CircularProgressIndicator()),
      );
    }
    if (devices.hostSupported == false) {
      return const Notice(
        tone: NoticeTone.error,
        icon: Icons.usb_off,
        title: 'This phone cannot write USB drives',
        body:
            'It does not support USB host mode (OTG), which is needed to '
            'talk to a drive. Nothing can be flashed from this phone.',
      );
    }
    if (devices.devices.isEmpty) {
      return Column(
        children: [
          const Notice(
            tone: NoticeTone.neutral,
            icon: Icons.usb,
            title: 'No USB drive connected',
            body:
                'Plug in a flash drive with a USB OTG adapter, or a USB-C drive directly.',
          ),
          if (devices.failure != null) ...[
            const SizedBox(height: 12),
            Notice.failure(devices.failure!),
          ],
        ],
      );
    }
    return Column(
      children: [
        for (final device in devices.devices) ...[
          _DriveCard(devices: devices, device: device),
          const SizedBox(height: 12),
        ],
      ],
    );
  }
}

class _DriveCard extends StatelessWidget {
  const _DriveCard({required this.devices, required this.device});

  final DeviceController devices;
  final UsbDeviceInfo device;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final selected = devices.selectedId == device.deviceId;
    final report = selected ? devices.report : null;
    final failure = selected ? devices.failure : null;
    final checking = selected && devices.checking;

    return Card(
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(16),
        side: selected
            ? BorderSide(color: theme.colorScheme.primary, width: 2)
            : BorderSide.none,
      ),
      child: Column(
        children: [
          ListTile(
            contentPadding: const EdgeInsets.fromLTRB(16, 8, 12, 8),
            leading: const Icon(Icons.usb),
            title: Text(device.label),
            subtitle: Text('USB ID ${device.usbId}'),
            trailing: checking
                ? const Padding(
                    padding: EdgeInsets.all(12),
                    child: SizedBox.square(
                      dimension: 24,
                      child: CircularProgressIndicator(strokeWidth: 3),
                    ),
                  )
                : OutlinedButton(
                    onPressed: devices.checking
                        ? null
                        : () => devices.check(device),
                    child: Text(report == null ? 'Check drive' : 'Check again'),
                  ),
          ),
          if (report != null || failure != null)
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 0, 16, 16),
              child: Column(
                children: [
                  if (report != null) _DriveReport(report: report),
                  if (failure != null) Notice.failure(failure),
                ],
              ),
            ),
        ],
      ),
    );
  }
}

class _DriveReport extends StatelessWidget {
  const _DriveReport({required this.report});

  final DeviceReport report;

  @override
  Widget build(BuildContext context) {
    return Column(
      children: [
        const Divider(height: 1),
        const SizedBox(height: 8),
        DetailRows(
          rows: [
            ('Vendor', reported(report.vendor)),
            ('Product', reported(report.product)),
            (
              'Capacity',
              '${report.capacityRounded}\n${report.capacityExact} bytes',
            ),
            ('Sector size', '${report.blockSize} bytes'),
            ('Removable', report.removable ? 'Yes' : 'No'),
          ],
        ),
        const SizedBox(height: 8),
        if (report.blockedReason != null)
          Notice(
            tone: NoticeTone.error,
            icon: Icons.block,
            title: 'This drive cannot be used',
            body: report.blockedReason!,
          )
        else ...[
          for (final warning in report.warnings) ...[
            Notice(
              tone: NoticeTone.warning,
              icon: Icons.warning_amber,
              body: warning,
            ),
            const SizedBox(height: 8),
          ],
          const Notice(
            tone: NoticeTone.success,
            icon: Icons.check_circle_outline,
            body:
                'This drive can be written. Nothing is erased until you confirm.',
          ),
        ],
      ],
    );
  }
}
