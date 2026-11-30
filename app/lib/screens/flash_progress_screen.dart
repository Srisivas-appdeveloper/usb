import 'package:flutter/material.dart';

import '../core/core_api.dart';
import '../format.dart';
import '../state/app_scope.dart';
import '../state/flash_controller.dart';
import '../theme.dart';
import '../widgets/notice.dart';
import '../widgets/screen_label.dart';
import '../widgets/usb_stick.dart';
import 'advisor_screen.dart';

/// Shows a job from its first write to its result. The stick fills while
/// the drive is written, is swept in the accent colour while it is
/// verified, and stays as it ended when the job stops.
class FlashProgressScreen extends StatelessWidget {
  const FlashProgressScreen({super.key});

  Future<void> _confirmCancel(
    BuildContext context,
    FlashController flash,
  ) async {
    final cancel = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: const Text('Stop flashing?'),
        content: const Text(
          'The drive will be left partly written and will not boot until it is flashed again.',
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(context, false),
            child: const Text('Keep going'),
          ),
          FilledButton(
            onPressed: () => Navigator.pop(context, true),
            child: const Text('Stop'),
          ),
        ],
      ),
    );
    if (cancel == true) await flash.cancel();
  }

  @override
  Widget build(BuildContext context) {
    final flash = AppScope.of(context).flash;
    return ListenableBuilder(
      listenable: flash,
      builder: (context, _) {
        final theme = Theme.of(context);
        final scheme = theme.colorScheme;
        final event = flash.event;
        final state = event?.state;
        final ended = event != null && event.state.isTerminal;

        // How far each pass got. A finished job shows both complete; a
        // stopped one shows where its last progress report left it.
        final progress = ended ? flash.lastRunning : event;
        final (written, verified) = switch ((state, progress?.state)) {
          (FlashState.done, _) => (1.0, 1.0),
          (_, FlashState.writing) => (progress!.progress, 0.0),
          (_, FlashState.verifyingWrite) => (1.0, progress!.progress),
          _ => (0.0, 0.0),
        };

        final drive = [
          flash.prompt?.vendor ?? '',
          flash.prompt?.product ?? '',
        ].where((part) => part.trim().isNotEmpty).join(' ');
        final driveName = drive.isEmpty ? 'the drive' : drive;
        final imageName =
            flash.prompt?.imageName ?? flash.image?.name ?? 'the image';

        final (label, headline) = switch (state) {
          FlashState.writing => (
            'Flashing',
            'Writing $imageName to $driveName',
          ),
          FlashState.verifyingWrite => (
            'Flashing',
            'Checking every byte on $driveName',
          ),
          FlashState.verifyingDownload => (
            'Setting up',
            'Checking the Ventoy file',
          ),
          FlashState.checkingDrive => ('Checking', 'Checking $driveName'),
          FlashState.partitioning => ('Setting up', 'Preparing $driveName'),
          FlashState.formatting => ('Setting up', 'Formatting $driveName'),
          FlashState.done => ('Finished', 'The drive is ready'),
          FlashState.failed => ('Flash failed', 'The drive was not finished'),
          FlashState.cancelled => ('Cancelled', 'Flashing was cancelled'),
          _ => ('Flashing', 'Starting'),
        };

        return PopScope(
          canPop: false,
          onPopInvokedWithResult: (didPop, _) {
            if (didPop) return;
            if (ended) {
              flash.dismissJob();
            } else {
              _confirmCancel(context, flash);
            }
          },
          child: Scaffold(
            body: SafeArea(
              bottom: false,
              child: SingleChildScrollView(
                padding: const EdgeInsets.fromLTRB(20, 16, 20, 24),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    ScreenLabel(label),
                    const SizedBox(height: 20),
                    Semantics(
                      header: true,
                      liveRegion: true,
                      child: Text(
                        headline,
                        style: theme.textTheme.headlineLarge,
                      ),
                    ),
                    const SizedBox(height: 28),
                    Row(
                      crossAxisAlignment: CrossAxisAlignment.center,
                      children: [
                        StickVessel(
                          level: written,
                          color: scheme.onSurface,
                          sweep: verified,
                          sweepColor: scheme.primary,
                          alarmed: state == FlashState.failed,
                          semanticLabel:
                              'The drive: ${(written * 100).floor()} percent written, '
                              '${(verified * 100).floor()} percent verified',
                        ),
                        const SizedBox(width: 20),
                        Expanded(
                          child: ended
                              ? _Outcome(event: event)
                              : _Numbers(event: event),
                        ),
                      ],
                    ),
                    const SizedBox(height: 28),
                    if (ended)
                      ..._resultDetails(context, event, flash.nextSteps)
                    else ...[
                      if (event?.message != null) ...[
                        Text(event!.message!),
                        const SizedBox(height: 12),
                      ],
                      const Notice(
                        tone: NoticeTone.neutral,
                        icon: Icons.usb,
                        body:
                            'Keep the drive connected. You can leave this screen: '
                            'flashing continues in the background.',
                      ),
                    ],
                    if (flash.failure != null) ...[
                      const SizedBox(height: 12),
                      Notice.failure(flash.failure!),
                    ],
                  ],
                ),
              ),
            ),
            bottomNavigationBar: SafeArea(
              key: const ValueKey('primary-action'),
              minimum: const EdgeInsets.fromLTRB(20, 8, 20, 16),
              child: ended
                  ? FilledButton(
                      onPressed: flash.dismissJob,
                      child: Text(
                        state == FlashState.done ? 'Done' : 'Back to start',
                      ),
                    )
                  : OutlinedButton(
                      onPressed: () => _confirmCancel(context, flash),
                      child: const Text('Cancel'),
                    ),
            ),
          ),
        );
      },
    );
  }

  /// What is said below the stick once the job has ended.
  static List<Widget> _resultDetails(
    BuildContext context,
    JobEvent event,
    List<String> nextSteps,
  ) {
    final theme = Theme.of(context);
    final error = event.error;
    return [
      if (error != null) ...[
        Notice(
          tone: NoticeTone.error,
          icon: Icons.error_outline,
          title: error.detail,
          body: error.hint,
        ),
        if (error.recoverable) ...[
          const SizedBox(height: 12),
          const Notice(
            tone: NoticeTone.neutral,
            icon: Icons.restore,
            body:
                'What was written so far is kept. Go back to the start '
                'screen to resume this flash.',
          ),
        ],
      ] else if (event.message != null)
        // Selectable so the SHA-256 can be copied and compared.
        SelectableText(event.message!, style: factStyle(context)),
      if (event.state == FlashState.done) ...[
        const SizedBox(height: 12),
        const Notice(
          tone: NoticeTone.success,
          icon: Icons.eject_outlined,
          body: 'You can unplug the drive now.',
        ),
        const SizedBox(height: 24),
        Semantics(
          header: true,
          child: Text(
            'Starting a computer from it',
            style: theme.textTheme.titleLarge,
          ),
        ),
        // The steps are the core's, from the plan this job was started
        // from.
        for (final (index, step) in nextSteps.indexed)
          Padding(
            padding: const EdgeInsets.only(top: 12),
            child: Row(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                SizedBox(
                  width: 28,
                  child: Text('${index + 1}.', style: factStyle(context)),
                ),
                Expanded(child: Text(step, style: theme.textTheme.bodyLarge)),
              ],
            ),
          ),
        const SizedBox(height: 12),
        Align(
          alignment: Alignment.centerLeft,
          child: OutlinedButton.icon(
            onPressed: () => Navigator.push(
              context,
              MaterialPageRoute<void>(builder: (_) => const AdvisorScreen()),
            ),
            icon: const Icon(Icons.laptop),
            label: const Text('Find the boot key of a laptop'),
          ),
        ),
      ],
    ];
  }
}

/// Progress, speed and time left, beside the stick while the job runs.
class _Numbers extends StatelessWidget {
  const _Numbers({required this.event});

  final JobEvent? event;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    final event = this.event;
    final verifying = event?.state == FlashState.verifyingWrite;
    final moving =
        event != null &&
        (event.state == FlashState.writing || verifying) &&
        event.bytesTotal > 0;

    if (!moving) {
      return Text(
        'Waiting for the drive',
        style: theme.textTheme.bodyLarge?.copyWith(
          color: scheme.onSurfaceVariant,
        ),
      );
    }
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(
          verifying ? 'Verifying' : 'Writing',
          style: theme.textTheme.labelLarge?.copyWith(color: scheme.primary),
        ),
        FittedBox(
          fit: BoxFit.scaleDown,
          alignment: Alignment.centerLeft,
          child: Text(
            '${(event.progress * 100).floor()}%',
            style: theme.textTheme.displayMedium,
          ),
        ),
        const SizedBox(height: 8),
        Text(
          '${formatBytes(event.bytesDone)} of ${formatBytes(event.bytesTotal)}',
          style: factStyle(context).copyWith(color: scheme.onSurface),
        ),
        const SizedBox(height: 4),
        Text(
          [
            if (event.speedBps > 0) formatSpeed(event.speedBps),
            if (event.etaS != null) formatRemaining(event.etaS!),
          ].join(' · '),
          style: factStyle(context),
        ),
      ],
    );
  }
}

/// The verdict beside the stick once the job has ended.
class _Outcome extends StatelessWidget {
  const _Outcome({required this.event});

  final JobEvent event;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    final error = event.error;
    final (icon, color, verdict) = switch (event.state) {
      FlashState.done => (
        Icons.check_circle,
        scheme.primary,
        'Written and verified',
      ),
      FlashState.cancelled => (
        Icons.cancel,
        scheme.onSurfaceVariant,
        'Stopped by you',
      ),
      _ => (Icons.error, scheme.error, 'Stopped by an error'),
    };

    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Icon(icon, size: 40, color: color),
        const SizedBox(height: 8),
        Text(verdict, style: theme.textTheme.titleMedium),
        if (error != null) ...[
          const SizedBox(height: 8),
          Text('Error code: ${error.code}', style: factStyle(context)),
        ],
      ],
    );
  }
}
