import 'package:flutter/material.dart';

import '../state/failure.dart';

enum NoticeTone { neutral, success, warning, error }

/// A tinted box carrying a short message, used for every status, warning
/// and error in the app so they look alike.
class Notice extends StatelessWidget {
  const Notice({
    super.key,
    required this.tone,
    required this.icon,
    this.title,
    required this.body,
  });

  /// A failure with its detail as the title and its recovery hint below.
  Notice.failure(AppFailure failure, {super.key})
    : tone = NoticeTone.error,
      icon = Icons.error_outline,
      title = failure.detail,
      body = failure.hint;

  final NoticeTone tone;
  final IconData icon;
  final String? title;
  final String body;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    final (background, foreground) = switch (tone) {
      NoticeTone.neutral => (
        scheme.surfaceContainerHigh,
        scheme.onSurfaceVariant,
      ),
      NoticeTone.success => (
        scheme.primaryContainer,
        scheme.onPrimaryContainer,
      ),
      NoticeTone.warning => (
        scheme.tertiaryContainer,
        scheme.onTertiaryContainer,
      ),
      NoticeTone.error => (scheme.errorContainer, scheme.onErrorContainer),
    };

    return Container(
      width: double.infinity,
      padding: const EdgeInsets.all(16),
      decoration: BoxDecoration(
        color: background,
        borderRadius: BorderRadius.circular(12),
      ),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Icon(icon, color: foreground),
          const SizedBox(width: 12),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                if (title != null) ...[
                  Text(
                    title!,
                    style: theme.textTheme.titleSmall?.copyWith(
                      color: foreground,
                    ),
                  ),
                  const SizedBox(height: 4),
                ],
                Text(
                  body,
                  style: theme.textTheme.bodyMedium?.copyWith(
                    color: foreground,
                  ),
                ),
              ],
            ),
          ),
        ],
      ),
    );
  }
}
