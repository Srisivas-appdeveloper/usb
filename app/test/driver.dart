import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

/// Steps a person takes in the app, shared by the widget tests.

Future<void> _openToken(WidgetTester tester, String key) async {
  final token = find.byKey(ValueKey(key));
  await tester.ensureVisible(token);
  await tester.pumpAndSettle();
  await tester.tap(token);
  await tester.pumpAndSettle();
}

/// Taps the image token and picks the file the fake platform offers.
Future<void> chooseImage(WidgetTester tester) async {
  await _openToken(tester, 'token-image');
  final choose = find.widgetWithIcon(OutlinedButton, Icons.folder_open);
  await tester.ensureVisible(choose);
  await tester.pumpAndSettle();
  await tester.tap(choose);
  await tester.pumpAndSettle();
}

/// Taps the drive token and picks the fake SanDisk stick, which has the
/// core check it.
Future<void> chooseDrive(WidgetTester tester) async {
  await _openToken(tester, 'token-drive');
  await tester.tap(find.widgetWithText(ListTile, 'SanDisk Ultra'));
  await tester.pumpAndSettle();
}

Future<void> chooseImageAndCheckDrive(WidgetTester tester) async {
  await chooseImage(tester);
  await chooseDrive(tester);
}

/// Builds a complete plan and presses the primary button, which starts a
/// job.
Future<void> startJob(WidgetTester tester) async {
  await chooseImageAndCheckDrive(tester);
  await tester.tap(
    find.descendant(
      of: find.byKey(const ValueKey('primary-action')),
      matching: find.bySubtype<FilledButton>(),
    ),
  );
  await tester.pumpAndSettle();
}
