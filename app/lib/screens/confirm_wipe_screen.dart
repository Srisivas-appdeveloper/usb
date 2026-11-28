import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../core/core_api.dart';
import '../format.dart';
import '../state/app_scope.dart';
import '../theme.dart';
import '../widgets/notice.dart';
import '../widgets/screen_label.dart';
import '../widgets/usb_stick.dart';

/// The last stop before anything is written. The screen turns to the
/// danger palette, names the drive that will be erased, and asks for the
/// last four digits of its capacity. The digits are checked by the core,
/// not here.
class ConfirmWipeScreen extends StatefulWidget {
  const ConfirmWipeScreen({super.key, required this.prompt});

  final ConfirmPrompt prompt;

  @override
  State<ConfirmWipeScreen> createState() => _ConfirmWipeScreenState();
}

class _ConfirmWipeScreenState extends State<ConfirmWipeScreen> {
  static const _digitCount = 4;

  final _digits = TextEditingController();
  bool _submitting = false;
  String? _error;

  @override
  void dispose() {
    _digits.dispose();
    super.dispose();
  }

  Future<void> _submit() async {
    setState(() {
      _submitting = true;
      _error = null;
    });
    final failure = await AppScope.of(context).flash.confirm(_digits.text);
    if (!mounted) return;
    setState(() {
      _submitting = false;
      _error = failure == null ? null : '${failure.detail}. ${failure.hint}';
    });
  }

  @override
  Widget build(BuildContext context) {
    final prompt = widget.prompt;
    final flash = AppScope.of(context).flash;

    return Theme(
      data: dangerTheme(Theme.of(context)),
      child: Builder(
        builder: (context) {
          final theme = Theme.of(context);
          final scheme = theme.colorScheme;
          final muted = theme.textTheme.bodyMedium?.copyWith(
            color: scheme.onSurfaceVariant,
          );
          final typed = _digits.text.length;

          return PopScope(
            canPop: false,
            onPopInvokedWithResult: (didPop, _) {
              if (!didPop) flash.cancel();
            },
            child: Scaffold(
              body: SafeArea(
                bottom: false,
                child: SingleChildScrollView(
                  padding: const EdgeInsets.fromLTRB(20, 4, 20, 24),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      Row(
                        children: [
                          const Expanded(child: ScreenLabel('Confirm erase')),
                          IconButton(
                            tooltip: 'Cancel',
                            onPressed: flash.cancel,
                            icon: const Icon(Icons.close),
                          ),
                        ],
                      ),
                      const SizedBox(height: 8),
                      Semantics(
                        header: true,
                        child: Text(
                          'Everything on this drive will be erased',
                          style: theme.textTheme.headlineLarge,
                        ),
                      ),
                      const SizedBox(height: 24),
                      Row(
                        crossAxisAlignment: CrossAxisAlignment.center,
                        children: [
                          // The contents drain as the digits are typed. It
                          // is a picture of what confirming means; nothing
                          // is erased until the job is confirmed.
                          StickVessel(
                            level: 1 - typed / _digitCount,
                            color: scheme.error,
                            alarmed: true,
                            semanticLabel: 'The drive that will be erased',
                          ),
                          const SizedBox(width: 20),
                          Expanded(
                            child: Column(
                              crossAxisAlignment: CrossAxisAlignment.start,
                              children: [
                                Text(reported(prompt.vendor), style: muted),
                                Text(
                                  reported(prompt.product),
                                  style: theme.textTheme.titleLarge,
                                ),
                                const SizedBox(height: 8),
                                Text(
                                  prompt.capacityRounded,
                                  style: theme.textTheme.headlineMedium,
                                ),
                              ],
                            ),
                          ),
                        ],
                      ),
                      const SizedBox(height: 16),
                      Text('Exact capacity', style: muted),
                      Text(
                        '${prompt.capacityExact} bytes',
                        style: factStyle(context).copyWith(
                          color: scheme.onSurface,
                          fontSize: theme.textTheme.titleLarge?.fontSize,
                        ),
                      ),
                      const SizedBox(height: 16),
                      Text('Will be replaced by', style: muted),
                      Text(
                        prompt.imageName,
                        style: theme.textTheme.titleMedium,
                      ),
                      Text(
                        formatBytes(prompt.imageBytes),
                        style: factStyle(context),
                      ),
                      if (prompt.resumeFromBytes > 0) ...[
                        const SizedBox(height: 12),
                        Notice(
                          tone: NoticeTone.neutral,
                          icon: Icons.restore,
                          body:
                              'Resuming: the first ${formatBytes(prompt.resumeFromBytes)} '
                              'is already on the drive and will be checked, not rewritten.',
                        ),
                      ],
                      for (final warning in prompt.warnings) ...[
                        const SizedBox(height: 12),
                        Notice(
                          tone: NoticeTone.warning,
                          icon: Icons.warning_amber,
                          body: warning,
                        ),
                      ],
                      const SizedBox(height: 24),
                      TextField(
                        controller: _digits,
                        enabled: !_submitting,
                        keyboardType: TextInputType.number,
                        inputFormatters: [
                          FilteringTextInputFormatter.digitsOnly,
                          LengthLimitingTextInputFormatter(_digitCount),
                        ],
                        textAlign: TextAlign.center,
                        style: factStyle(context).copyWith(
                          color: scheme.onSurface,
                          fontSize: theme.textTheme.headlineMedium?.fontSize,
                          letterSpacing: 8,
                        ),
                        decoration: InputDecoration(
                          labelText: 'Last 4 digits of the exact capacity',
                          helperText: 'Read them from the number above.',
                          helperMaxLines: 3,
                          errorText: _error,
                          errorMaxLines: 6,
                        ),
                        onChanged: (_) => setState(() {}),
                      ),
                    ],
                  ),
                ),
              ),
              bottomNavigationBar: SafeArea(
                key: const ValueKey('primary-action'),
                minimum: const EdgeInsets.fromLTRB(20, 8, 20, 16),
                child: FilledButton.icon(
                  onPressed: typed == _digitCount && !_submitting
                      ? _submit
                      : null,
                  icon: const Icon(Icons.delete_forever),
                  label: const Text('Erase drive and flash'),
                ),
              ),
            ),
          );
        },
      ),
    );
  }
}
