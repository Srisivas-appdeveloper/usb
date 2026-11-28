import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../core/core_api.dart';
import '../format.dart';
import '../state/app_scope.dart';
import '../widgets/detail_rows.dart';
import '../widgets/notice.dart';

/// The last stop before anything is written: shows which drive will be
/// erased and requires the last four digits of its capacity. The digits are
/// checked by the core, not here.
class ConfirmWipeScreen extends StatefulWidget {
  const ConfirmWipeScreen({super.key, required this.prompt});

  final ConfirmPrompt prompt;

  @override
  State<ConfirmWipeScreen> createState() => _ConfirmWipeScreenState();
}

class _ConfirmWipeScreenState extends State<ConfirmWipeScreen> {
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
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    final prompt = widget.prompt;
    final flash = AppScope.of(context).flash;

    return PopScope(
      canPop: false,
      onPopInvokedWithResult: (didPop, _) {
        if (!didPop) flash.cancel();
      },
      child: Scaffold(
        appBar: AppBar(
          leading: IconButton(
            tooltip: 'Cancel',
            onPressed: flash.cancel,
            icon: const Icon(Icons.close),
          ),
          title: const Text('Confirm erase'),
        ),
        body: SafeArea(
          bottom: false,
          child: ListView(
            padding: const EdgeInsets.fromLTRB(16, 8, 16, 24),
            children: [
              Icon(Icons.warning_amber_rounded, size: 56, color: scheme.error),
              const SizedBox(height: 12),
              Text(
                'Everything on this drive will be erased',
                textAlign: TextAlign.center,
                style: theme.textTheme.headlineSmall,
              ),
              const SizedBox(height: 24),
              Card(
                child: Padding(
                  padding: const EdgeInsets.all(16),
                  child: DetailRows(
                    rows: [
                      ('Vendor', reported(prompt.vendor)),
                      ('Product', reported(prompt.product)),
                      (
                        'Capacity',
                        '${prompt.capacityExact} bytes\n${prompt.capacityRounded}',
                      ),
                      (
                        'Image',
                        '${prompt.imageName}\n${formatBytes(prompt.imageBytes)}',
                      ),
                    ],
                  ),
                ),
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
                  LengthLimitingTextInputFormatter(4),
                ],
                textAlign: TextAlign.center,
                style: theme.textTheme.headlineMedium?.copyWith(
                  letterSpacing: 8,
                ),
                decoration: InputDecoration(
                  labelText: 'Last 4 digits of the capacity in bytes',
                  helperText: 'Read them from the capacity shown above.',
                  errorText: _error,
                  errorMaxLines: 4,
                ),
                onChanged: (_) => setState(() {}),
              ),
            ],
          ),
        ),
        bottomNavigationBar: SafeArea(
          key: const ValueKey('primary-action'),
          minimum: const EdgeInsets.fromLTRB(16, 8, 16, 16),
          child: FilledButton.icon(
            style: FilledButton.styleFrom(
              backgroundColor: scheme.error,
              foregroundColor: scheme.onError,
            ),
            onPressed: _digits.text.length == 4 && !_submitting
                ? _submit
                : null,
            icon: const Icon(Icons.delete_forever),
            label: const Text('Erase drive and flash'),
          ),
        ),
      ),
    );
  }
}
