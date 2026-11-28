import 'package:bootpilot/format.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  test('bytes are shown in decimal units', () {
    expect(formatBytes(30752636928), '30.8 GB');
    expect(formatBytes(1000204886016), '1.0 TB');
    expect(formatBytes(4500000), '4.5 MB');
    expect(formatBytes(999), '999 bytes');
    expect(formatSpeed(25000000), '25.0 MB/s');
  });

  test('remaining time is rounded to what a person would say', () {
    expect(formatRemaining(40), 'under a minute left');
    expect(formatRemaining(124), 'about 2 min left');
    expect(formatRemaining(3600), 'about 1 h left');
    expect(formatRemaining(5400), 'about 1 h 30 min left');
  });
}
