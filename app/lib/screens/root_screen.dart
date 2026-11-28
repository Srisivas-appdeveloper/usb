import 'package:flutter/material.dart';

import '../core/core_api.dart';
import '../state/app_scope.dart';
import 'confirm_wipe_screen.dart';
import 'device_screen.dart';
import 'flash_progress_screen.dart';

/// Shows the screen that matches the job's state: setup when there is no
/// job, then confirmation, then progress and the result.
///
/// The screen follows the state rather than a navigation stack, so a UI
/// that restarts while a flash is running lands on the right screen.
class RootScreen extends StatelessWidget {
  const RootScreen({super.key});

  @override
  Widget build(BuildContext context) {
    final flash = AppScope.of(context).flash;
    return ListenableBuilder(
      listenable: flash,
      builder: (context, _) {
        final Widget screen;
        if (flash.jobId == null) {
          screen = const DeviceScreen();
        } else if (flash.event?.state == FlashState.awaitingConfirm &&
            flash.event?.confirm != null) {
          screen = ConfirmWipeScreen(prompt: flash.event!.confirm!);
        } else {
          screen = const FlashProgressScreen();
        }
        return AnimatedSwitcher(
          duration: const Duration(milliseconds: 200),
          child: screen,
        );
      },
    );
  }
}
