import 'package:flutter/material.dart';

import '../theme.dart';

/// How settled a part of the plan is, and how its token is drawn.
enum TokenState {
  /// Nothing chosen yet: a blank to fill in.
  empty,

  /// Proposed but not yet accepted by the user: outlined. Today this marks
  /// the remembered image and drive of an interrupted flash, which the user
  /// has to choose again; a suggested plan will look the same.
  tentative,

  /// Chosen or accepted by the user: solid.
  accepted,

  /// Chosen, but the core refuses it.
  refused,
}

/// One tappable part of the plan sentence.
class SentenceToken extends StatelessWidget {
  const SentenceToken({
    super.key,
    required this.label,
    required this.semanticLabel,
    required this.state,
    required this.onTap,
  });

  final String label;

  /// What a screen reader says, e.g. "Image: ubuntu.iso".
  final String semanticLabel;
  final TokenState state;

  /// Null for a part that cannot be changed where the sentence is shown.
  final VoidCallback? onTap;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    final (fill, border, foreground) = switch (state) {
      TokenState.empty => (
        Colors.transparent,
        Colors.transparent,
        scheme.onSurfaceVariant,
      ),
      TokenState.tentative => (
        Colors.transparent,
        scheme.primary,
        scheme.primary,
      ),
      TokenState.accepted => (scheme.primary, scheme.primary, scheme.onPrimary),
      TokenState.refused => (Colors.transparent, scheme.error, scheme.error),
    };
    final radius = BorderRadius.circular(14);
    final duration = motionDuration(context, const Duration(milliseconds: 220));

    return Semantics(
      container: true,
      button: onTap != null,
      label: semanticLabel,
      hint: onTap == null ? null : 'Double tap to change',
      onTap: onTap,
      child: ExcludeSemantics(
        child: Material(
          color: Colors.transparent,
          child: InkWell(
            onTap: onTap,
            borderRadius: radius,
            child: AnimatedContainer(
              duration: duration,
              constraints: const BoxConstraints(minHeight: 48),
              padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 4),
              decoration: BoxDecoration(
                color: fill,
                borderRadius: radius,
                border: Border.all(color: border, width: 2),
              ),
              // A row shrinks to its label, centres it in the 48 dp minimum
              // height, and still lets a long label wrap.
              child: Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  Flexible(
                    child: AnimatedSwitcher(
                      duration: duration,
                      child: Text(
                        label,
                        key: ValueKey(label),
                        style: theme.textTheme.headlineLarge?.copyWith(
                          color: foreground,
                          // A blank is underlined like a line to write on.
                          decoration: state == TokenState.empty
                              ? TextDecoration.underline
                              : null,
                          decorationStyle: TextDecorationStyle.dashed,
                          decorationColor: foreground,
                          decorationThickness: 1.5,
                        ),
                      ),
                    ),
                  ),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }
}
