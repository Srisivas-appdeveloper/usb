import 'dart:math' as math;

import 'package:flutter/material.dart';

import '../theme.dart';

/// The USB drive as an object on screen: a dashed outline hovering below
/// the phone's port while nothing is connected, a solid stick pushed into
/// the port once a drive is.
///
/// [child], if given, is laid out on the stick's body, which grows to fit
/// it. Without one the stick fills the space it is given, which is how
/// [StickVessel] uses it.
class UsbStick extends StatefulWidget {
  const UsbStick({
    super.key,
    required this.plugged,
    required this.refused,
    required this.semanticLabel,
    this.contents,
    this.onTap,
    this.child,
  });

  final bool plugged;

  /// Whether the core refuses this drive; it is then drawn in the danger
  /// colour.
  final bool refused;

  /// What a screen reader says about the drive.
  final String semanticLabel;

  /// What is drawn inside the body, if anything.
  final StickContents? contents;

  /// Called when the stick is tapped. Without it the stick is a picture,
  /// not a button.
  final VoidCallback? onTap;
  final Widget? child;

  @override
  State<UsbStick> createState() => _UsbStickState();
}

class _UsbStickState extends State<UsbStick>
    with SingleTickerProviderStateMixin {
  /// How far the unplugged stick hangs below the port.
  static const _travel = 26.0;
  static const _portDepth = 18.0;
  static const _connectorHeight = 40.0;

  late final AnimationController _plug = AnimationController(
    vsync: this,
    value: widget.plugged ? 1 : 0,
  );

  @override
  void didUpdateWidget(UsbStick oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.plugged != oldWidget.plugged) {
      _plug.animateTo(
        widget.plugged ? 1 : 0,
        duration: motionDuration(context, const Duration(milliseconds: 450)),
        curve: Curves.easeOutCubic,
      );
    }
  }

  @override
  void dispose() {
    _plug.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;

    final tappable = widget.onTap != null;

    return Semantics(
      container: true,
      button: tappable,
      image: !tappable,
      label: widget.semanticLabel,
      hint: tappable ? 'Double tap to choose a drive' : null,
      onTap: widget.onTap,
      child: ExcludeSemantics(
        child: GestureDetector(
          behavior: HitTestBehavior.opaque,
          onTap: widget.onTap,
          child: AnimatedBuilder(
            animation: _plug,
            builder: (context, body) {
              return CustomPaint(
                painter: _PortPainter(
                  color: scheme.outlineVariant,
                  depth: _portDepth,
                ),
                child: Padding(
                  padding: const EdgeInsets.only(top: 8, bottom: _travel),
                  child: Transform.translate(
                    offset: Offset(0, (1 - _plug.value) * _travel),
                    child: CustomPaint(
                      painter: _StickPainter(
                        plugged: _plug.value,
                        connectorHeight: _connectorHeight,
                        outline: widget.refused
                            ? scheme.error
                            : scheme.onSurface,
                        ghost: scheme.onSurfaceVariant,
                        body: scheme.surfaceContainerLow,
                        connector: scheme.surfaceContainerHighest,
                        contents: widget.contents,
                      ),
                      child: body,
                    ),
                  ),
                ),
              );
            },
            child: widget.child == null
                ? const SizedBox.expand()
                : Padding(
                    padding: const EdgeInsets.fromLTRB(
                      20,
                      _connectorHeight + 24,
                      20,
                      28,
                    ),
                    child: widget.child,
                  ),
          ),
        ),
      ),
    );
  }
}

/// The phone's edge and its USB socket, above the stick.
class _PortPainter extends CustomPainter {
  const _PortPainter({required this.color, required this.depth});

  final Color color;
  final double depth;

  @override
  void paint(Canvas canvas, Size size) {
    final paint = Paint()
      ..color = color
      ..style = PaintingStyle.stroke
      ..strokeWidth = 3
      ..strokeCap = StrokeCap.round;
    final socketWidth = _connectorWidth(size.width) + 16;
    final left = (size.width - socketWidth) / 2;
    final right = left + socketWidth;
    canvas.drawPath(
      Path()
        ..moveTo(0, 1.5)
        ..lineTo(left, 1.5)
        ..lineTo(left, depth)
        ..moveTo(right, depth)
        ..lineTo(right, 1.5)
        ..lineTo(size.width, 1.5),
      paint,
    );
  }

  @override
  bool shouldRepaint(_PortPainter oldDelegate) =>
      color != oldDelegate.color || depth != oldDelegate.depth;
}

double _connectorWidth(double stickWidth) => math.min(stickWidth * 0.42, 104);

/// The stick itself: a connector on top of a rounded body.
class _StickPainter extends CustomPainter {
  const _StickPainter({
    required this.plugged,
    required this.connectorHeight,
    required this.outline,
    required this.ghost,
    required this.body,
    required this.connector,
    required this.contents,
  });

  /// 0 for the unplugged outline, 1 for the connected stick.
  final double plugged;
  final double connectorHeight;
  final Color outline;
  final Color ghost;
  final Color body;
  final Color connector;
  final StickContents? contents;

  @override
  void paint(Canvas canvas, Size size) {
    final connectorWidth = _connectorWidth(size.width);
    final connectorRect = RRect.fromRectAndCorners(
      Rect.fromLTWH(
        (size.width - connectorWidth) / 2,
        0,
        connectorWidth,
        connectorHeight,
      ),
      topLeft: const Radius.circular(5),
      topRight: const Radius.circular(5),
    );
    final bodyRect = RRect.fromRectAndRadius(
      Rect.fromLTWH(
        0,
        connectorHeight,
        size.width,
        size.height - connectorHeight,
      ),
      const Radius.circular(24),
    );
    final shape = Path()
      ..addRRect(connectorRect)
      ..addRRect(bodyRect);

    if (plugged < 1) {
      canvas.drawPath(
        _dashed(shape),
        Paint()
          ..color = ghost.withValues(alpha: 1 - plugged)
          ..style = PaintingStyle.stroke
          ..strokeWidth = 2.5
          ..strokeCap = StrokeCap.round,
      );
    }
    if (plugged > 0) {
      canvas.drawRRect(
        connectorRect,
        Paint()..color = connector.withValues(alpha: plugged),
      );
      canvas.drawRRect(
        bodyRect,
        Paint()..color = body.withValues(alpha: plugged),
      );

      final contents = this.contents;
      if (contents != null) {
        // The contents stand in the body like liquid in a vessel: each
        // layer is a level measured up from the bottom.
        final chamber = bodyRect.deflate(7);
        canvas.save();
        canvas.clipRRect(chamber);
        for (final (level, color) in [
          (contents.level, contents.color),
          (contents.sweep, contents.sweepColor),
        ]) {
          final height = chamber.height * level.clamp(0.0, 1.0);
          canvas.drawRect(
            Rect.fromLTWH(
              chamber.left,
              chamber.bottom - height,
              chamber.width,
              height,
            ),
            Paint()..color = color,
          );
        }
        canvas.restore();
      }

      final stroke = Paint()
        ..color = outline.withValues(alpha: plugged)
        ..style = PaintingStyle.stroke
        ..strokeWidth = 2.5;
      canvas.drawPath(shape, stroke);

      // The two contact windows every USB-A plug has.
      final window = connectorWidth * 0.16;
      final top = connectorHeight * 0.34;
      for (final side in [-1.0, 1.0]) {
        final centre = size.width / 2 + side * connectorWidth * 0.2;
        canvas.drawRect(
          Rect.fromLTWH(centre - window / 2, top, window, window),
          stroke,
        );
      }
    }
  }

  Path _dashed(Path source) {
    const dash = 9.0;
    const space = 7.0;
    final dashed = Path();
    for (final metric in source.computeMetrics()) {
      for (var start = 0.0; start < metric.length; start += dash + space) {
        dashed.addPath(
          metric.extractPath(start, math.min(start + dash, metric.length)),
          Offset.zero,
        );
      }
    }
    return dashed;
  }

  @override
  bool shouldRepaint(_StickPainter oldDelegate) =>
      plugged != oldDelegate.plugged ||
      connectorHeight != oldDelegate.connectorHeight ||
      outline != oldDelegate.outline ||
      ghost != oldDelegate.ghost ||
      body != oldDelegate.body ||
      connector != oldDelegate.connector ||
      contents != oldDelegate.contents;
}

/// What stands inside the stick's body.
///
/// Two layers exist today: what has been written, and the verification
/// pass rising over it. Later layers (partitions, the images on a
/// multiboot drive) belong here as further levels.
@immutable
class StickContents {
  const StickContents({
    required this.level,
    required this.color,
    this.sweep = 0,
    this.sweepColor = Colors.transparent,
  });

  /// How full the body is, from 0 to 1.
  final double level;
  final Color color;

  /// How far the second pass has risen over the contents, from 0 to 1.
  final double sweep;
  final Color sweepColor;

  @override
  bool operator ==(Object other) =>
      other is StickContents &&
      level == other.level &&
      color == other.color &&
      sweep == other.sweep &&
      sweepColor == other.sweepColor;

  @override
  int get hashCode => Object.hash(level, color, sweep, sweepColor);
}

/// A small stick shown beside text, whose contents rise and fall: filling
/// while a drive is written, swept while it is verified, draining before a
/// wipe. Changes of level are animated unless the system asks for reduced
/// motion.
class StickVessel extends StatelessWidget {
  const StickVessel({
    super.key,
    required this.level,
    required this.color,
    this.sweep = 0,
    this.sweepColor = Colors.transparent,
    this.alarmed = false,
    required this.semanticLabel,
  });

  final double level;
  final Color color;
  final double sweep;
  final Color sweepColor;

  /// Whether to outline the stick in the danger colour.
  final bool alarmed;
  final String semanticLabel;

  @override
  Widget build(BuildContext context) {
    final duration = motionDuration(context, const Duration(milliseconds: 350));
    return TweenAnimationBuilder<double>(
      tween: Tween(end: level),
      duration: duration,
      curve: Curves.easeOut,
      builder: (context, level, _) => TweenAnimationBuilder<double>(
        tween: Tween(end: sweep),
        duration: duration,
        curve: Curves.easeOut,
        builder: (context, sweep, _) => SizedBox(
          width: 108,
          height: 232,
          child: UsbStick(
            plugged: true,
            refused: alarmed,
            semanticLabel: semanticLabel,
            contents: StickContents(
              level: level,
              color: color,
              sweep: sweep,
              sweepColor: sweepColor,
            ),
          ),
        ),
      ),
    );
  }
}
