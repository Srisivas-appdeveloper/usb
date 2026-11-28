import 'package:flutter/material.dart';

import '../core/core_api.dart';
import '../format.dart';
import '../state/app_scope.dart';
import '../state/flash_controller.dart';
import '../widgets/notice.dart';

/// Shows a job from its first write to its result, following the job's
/// events as they arrive.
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
        final event = flash.event;
        final ended = event != null && event.state.isTerminal;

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
            appBar: AppBar(
              automaticallyImplyLeading: false,
              title: Text(switch (event?.state) {
                FlashState.done => 'Finished',
                FlashState.failed => 'Flash failed',
                FlashState.cancelled => 'Cancelled',
                _ => 'Flashing',
              }),
            ),
            body: SafeArea(
              bottom: false,
              child: ListView(
                padding: const EdgeInsets.fromLTRB(16, 24, 16, 24),
                children: [
                  if (event == null || !ended)
                    _Progress(event: event)
                  else
                    _Result(event: event),
                  if (flash.failure != null) ...[
                    const SizedBox(height: 16),
                    Notice.failure(flash.failure!),
                  ],
                ],
              ),
            ),
            bottomNavigationBar: SafeArea(
              key: const ValueKey('primary-action'),
              minimum: const EdgeInsets.fromLTRB(16, 8, 16, 16),
              child: ended
                  ? FilledButton(
                      onPressed: flash.dismissJob,
                      child: Text(
                        event.state == FlashState.done
                            ? 'Done'
                            : 'Back to start',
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
}

class _Progress extends StatelessWidget {
  const _Progress({required this.event});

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

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Row(
          children: [
            Expanded(
              child: _Step(
                label: 'Write',
                icon: Icons.edit_outlined,
                active: !verifying,
                done: verifying,
              ),
            ),
            const SizedBox(width: 12),
            Expanded(
              child: _Step(
                label: 'Verify',
                icon: Icons.fact_check_outlined,
                active: verifying,
                done: false,
              ),
            ),
          ],
        ),
        const SizedBox(height: 40),
        Text(
          moving ? '${(event.progress * 100).floor()}%' : '…',
          textAlign: TextAlign.center,
          style: theme.textTheme.displayMedium?.copyWith(color: scheme.primary),
        ),
        const SizedBox(height: 16),
        LinearProgressIndicator(value: moving ? event.progress : null),
        const SizedBox(height: 16),
        if (moving) ...[
          Text(
            '${formatBytes(event.bytesDone)} of ${formatBytes(event.bytesTotal)}',
            textAlign: TextAlign.center,
            style: theme.textTheme.titleMedium,
          ),
          const SizedBox(height: 4),
          Text(
            [
              if (event.speedBps > 0) formatSpeed(event.speedBps),
              if (event.etaS != null) formatRemaining(event.etaS!),
            ].join(' · '),
            textAlign: TextAlign.center,
            style: theme.textTheme.bodyMedium?.copyWith(
              color: scheme.onSurfaceVariant,
            ),
          ),
        ],
        if (event?.message != null) ...[
          const SizedBox(height: 12),
          Text(event!.message!, textAlign: TextAlign.center),
        ],
        const SizedBox(height: 40),
        const Notice(
          tone: NoticeTone.neutral,
          icon: Icons.usb,
          body:
              'Keep the drive connected. You can leave this screen: '
              'flashing continues in the background.',
        ),
      ],
    );
  }
}

class _Step extends StatelessWidget {
  const _Step({
    required this.label,
    required this.icon,
    required this.active,
    required this.done,
  });

  final String label;
  final IconData icon;
  final bool active;
  final bool done;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    final highlighted = active || done;
    final foreground = highlighted
        ? scheme.onPrimaryContainer
        : scheme.onSurfaceVariant;
    return Container(
      padding: const EdgeInsets.symmetric(vertical: 12, horizontal: 16),
      decoration: BoxDecoration(
        color: highlighted
            ? scheme.primaryContainer
            : scheme.surfaceContainerHigh,
        borderRadius: BorderRadius.circular(12),
        border: active ? Border.all(color: scheme.primary, width: 2) : null,
      ),
      child: Row(
        mainAxisAlignment: MainAxisAlignment.center,
        children: [
          Icon(done ? Icons.check : icon, size: 20, color: foreground),
          const SizedBox(width: 8),
          Text(
            label,
            style: theme.textTheme.labelLarge?.copyWith(color: foreground),
          ),
        ],
      ),
    );
  }
}

class _Result extends StatelessWidget {
  const _Result({required this.event});

  final JobEvent event;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    final error = event.error;
    final (icon, color, headline) = switch (event.state) {
      FlashState.done => (
        Icons.check_circle,
        scheme.primary,
        'The drive is ready',
      ),
      FlashState.cancelled => (
        Icons.cancel,
        scheme.onSurfaceVariant,
        'Flashing was cancelled',
      ),
      _ => (Icons.error, scheme.error, 'The drive was not finished'),
    };

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Icon(icon, size: 72, color: color),
        const SizedBox(height: 16),
        Text(
          headline,
          textAlign: TextAlign.center,
          style: theme.textTheme.headlineSmall,
        ),
        const SizedBox(height: 24),
        if (error != null) ...[
          Notice(
            tone: NoticeTone.error,
            icon: Icons.error_outline,
            title: error.detail,
            body: error.hint,
          ),
          const SizedBox(height: 12),
          Text(
            'Error code: ${error.code}',
            textAlign: TextAlign.center,
            style: theme.textTheme.bodySmall?.copyWith(
              color: scheme.onSurfaceVariant,
            ),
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
          SelectableText(
            event.message!,
            textAlign: TextAlign.center,
            style: theme.textTheme.bodyLarge,
          ),
        if (event.state == FlashState.done) ...[
          const SizedBox(height: 24),
          const Notice(
            tone: NoticeTone.success,
            icon: Icons.eject_outlined,
            body: 'You can unplug the drive now.',
          ),
        ],
      ],
    );
  }
}
