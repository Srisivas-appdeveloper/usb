/// Formats a byte count in decimal units, matching how the core describes
/// drive capacities.
String formatBytes(int bytes) {
  const units = [
    ('TB', 1000000000000),
    ('GB', 1000000000),
    ('MB', 1000000),
    ('kB', 1000),
  ];
  for (final (unit, size) in units) {
    if (bytes >= size) {
      return '${(bytes / size).toStringAsFixed(1)} $unit';
    }
  }
  return '$bytes bytes';
}

String formatSpeed(int bytesPerSecond) => '${formatBytes(bytesPerSecond)}/s';

/// Formats a remaining time coarsely: seconds under a minute, then minutes,
/// then hours and minutes.
String formatRemaining(int seconds) {
  if (seconds < 60) return 'under a minute left';
  final minutes = (seconds / 60).round();
  if (minutes < 60) return 'about $minutes min left';
  final hours = minutes ~/ 60;
  final rest = minutes % 60;
  return rest == 0 ? 'about $hours h left' : 'about $hours h $rest min left';
}

/// Shows text a device reported about itself, or says that it reported none.
String reported(String value) =>
    value.trim().isEmpty ? '(not reported)' : value;
