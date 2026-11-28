import 'package:flutter/material.dart';

/// The small spaced-out line at the top of every screen that says where
/// you are.
class ScreenLabel extends StatelessWidget {
  const ScreenLabel(this.text, {super.key});

  final String text;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return Semantics(
      label: text,
      child: ExcludeSemantics(
        child: Text(
          text.toUpperCase(),
          style: theme.textTheme.labelLarge?.copyWith(
            color: theme.colorScheme.onSurfaceVariant,
            letterSpacing: 3,
          ),
        ),
      ),
    );
  }
}
