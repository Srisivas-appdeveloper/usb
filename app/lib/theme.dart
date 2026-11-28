import 'package:flutter/material.dart';

/// The display face, used for the plan sentence and headlines.
const displayFontFamily = 'Bricolage';

/// The app's colours: warm neutrals, one accent, one danger.
class Palette {
  const Palette({
    required this.background,
    required this.surface,
    required this.surfaceHigh,
    required this.surfaceHighest,
    required this.line,
    required this.ink,
    required this.muted,
    required this.accent,
    required this.onAccent,
    required this.accentWash,
    required this.danger,
    required this.onDanger,
    required this.dangerBackground,
  });

  final Color background;
  final Color surface;
  final Color surfaceHigh;
  final Color surfaceHighest;
  final Color line;
  final Color ink;
  final Color muted;
  final Color accent;
  final Color onAccent;
  final Color accentWash;
  final Color danger;
  final Color onDanger;
  final Color dangerBackground;

  static const dark = Palette(
    background: Color(0xFF12110E),
    surface: Color(0xFF1D1B16),
    surfaceHigh: Color(0xFF28251E),
    surfaceHighest: Color(0xFF332F27),
    line: Color(0xFF3A362D),
    ink: Color(0xFFEFE9DC),
    muted: Color(0xFF9A927F),
    accent: Color(0xFFC6F24E),
    onAccent: Color(0xFF12110E),
    accentWash: Color(0xFF2A3312),
    danger: Color(0xFFFF5A3C),
    onDanger: Color(0xFF12110E),
    dangerBackground: Color(0xFF2A0D08),
  );

  static const light = Palette(
    background: Color(0xFFF3EFE6),
    surface: Color(0xFFE8E2D4),
    surfaceHigh: Color(0xFFDDD6C5),
    surfaceHighest: Color(0xFFD2CAB7),
    line: Color(0xFFCFC7B4),
    ink: Color(0xFF1B1A17),
    muted: Color(0xFF5F594D),
    accent: Color(0xFF4F6B00),
    onAccent: Color(0xFFF3EFE6),
    accentWash: Color(0xFFDDE8B8),
    danger: Color(0xFFB02A14),
    onDanger: Color(0xFFFFFFFF),
    dangerBackground: Color(0xFFFBE4DD),
  );
}

ThemeData buildTheme(Brightness brightness) {
  final palette = brightness == Brightness.dark ? Palette.dark : Palette.light;
  final scheme = ColorScheme(
    brightness: brightness,
    primary: palette.accent,
    onPrimary: palette.onAccent,
    primaryContainer: palette.accentWash,
    onPrimaryContainer: palette.ink,
    secondary: palette.ink,
    onSecondary: palette.background,
    secondaryContainer: palette.surfaceHigh,
    onSecondaryContainer: palette.ink,
    tertiary: palette.accent,
    onTertiary: palette.onAccent,
    error: palette.danger,
    onError: palette.onDanger,
    errorContainer: palette.dangerBackground,
    onErrorContainer: palette.ink,
    surface: palette.background,
    onSurface: palette.ink,
    onSurfaceVariant: palette.muted,
    surfaceContainerLowest: palette.background,
    surfaceContainerLow: palette.surface,
    surfaceContainer: palette.surface,
    surfaceContainerHigh: palette.surfaceHigh,
    surfaceContainerHighest: palette.surfaceHighest,
    outline: palette.muted,
    outlineVariant: palette.line,
  );
  final shape = RoundedRectangleBorder(borderRadius: BorderRadius.circular(16));
  const buttonSize = Size(64, 56);

  final base = ThemeData(useMaterial3: true, colorScheme: scheme);
  TextStyle? display(TextStyle? style) => style?.copyWith(
    fontFamily: displayFontFamily,
    fontWeight: FontWeight.w700,
    height: 1.15,
  );

  return base.copyWith(
    scaffoldBackgroundColor: scheme.surface,
    textTheme: base.textTheme.copyWith(
      displayMedium: display(base.textTheme.displayMedium),
      headlineLarge: display(base.textTheme.headlineLarge),
      headlineMedium: display(base.textTheme.headlineMedium),
      headlineSmall: display(base.textTheme.headlineSmall),
      titleLarge: display(base.textTheme.titleLarge),
    ),
    filledButtonTheme: FilledButtonThemeData(
      style: FilledButton.styleFrom(minimumSize: buttonSize, shape: shape),
    ),
    outlinedButtonTheme: OutlinedButtonThemeData(
      style: OutlinedButton.styleFrom(minimumSize: buttonSize, shape: shape),
    ),
    textButtonTheme: TextButtonThemeData(
      style: TextButton.styleFrom(
        minimumSize: const Size(64, 48),
        foregroundColor: scheme.onSurface,
      ),
    ),
    inputDecorationTheme: InputDecorationTheme(
      border: OutlineInputBorder(borderRadius: BorderRadius.circular(12)),
    ),
    bottomSheetTheme: BottomSheetThemeData(
      backgroundColor: scheme.surfaceContainerLow,
      surfaceTintColor: Colors.transparent,
      showDragHandle: true,
      shape: const RoundedRectangleBorder(
        borderRadius: BorderRadius.vertical(top: Radius.circular(24)),
      ),
    ),
    dialogTheme: DialogThemeData(
      shape: shape,
      backgroundColor: scheme.surfaceContainerLow,
    ),
  );
}

/// The palette of the confirm-wipe screen: the same theme with the danger
/// colour in place of the accent and the danger background behind it, so
/// the one screen that destroys data looks like no other.
ThemeData dangerTheme(ThemeData base) {
  final scheme = base.colorScheme;
  return base.copyWith(
    scaffoldBackgroundColor: scheme.errorContainer,
    colorScheme: scheme.copyWith(
      primary: scheme.error,
      onPrimary: scheme.onError,
      surface: scheme.errorContainer,
    ),
  );
}

/// The style for facts read off a device or computed by the core: byte
/// counts, USB IDs, hashes, error codes.
TextStyle factStyle(BuildContext context) {
  final theme = Theme.of(context);
  return theme.textTheme.bodyMedium!.copyWith(
    fontFamily: 'monospace',
    color: theme.colorScheme.onSurfaceVariant,
    fontFeatures: const [FontFeature.tabularFigures()],
  );
}

/// [duration], or zero when the system asks for reduced motion.
Duration motionDuration(BuildContext context, Duration duration) =>
    MediaQuery.disableAnimationsOf(context) ? Duration.zero : duration;
