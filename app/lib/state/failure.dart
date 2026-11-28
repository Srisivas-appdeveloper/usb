import '../core/core_api.dart';
import '../platform/platform_bridge.dart';

/// A failure in the form every screen shows it: what happened and what the
/// user can do about it.
class AppFailure {
  const AppFailure({
    required this.code,
    required this.detail,
    required this.hint,
  });

  factory AppFailure.from(Object error) => switch (error) {
    ApiError() => AppFailure(
      code: error.code,
      detail: error.detail,
      hint: error.hint,
    ),
    PlatformFailure() => AppFailure(
      code: error.code,
      detail: error.detail,
      hint: error.hint,
    ),
    _ => AppFailure(
      code: 'UNEXPECTED',
      detail: error.toString(),
      hint: 'Restart the app and try again.',
    ),
  };

  final String code;
  final String detail;
  final String hint;
}
