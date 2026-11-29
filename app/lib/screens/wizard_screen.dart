import 'package:flutter/material.dart';

import '../core/core_api.dart';
import '../format.dart';
import '../plan/plan_sentence.dart';
import '../platform/platform_bridge.dart';
import '../state/app_scope.dart';
import '../state/failure.dart';
import '../theme.dart';
import '../widgets/notice.dart';
import '../widgets/plan_sentence_view.dart';
import '../widgets/screen_label.dart';
import '../widgets/sentence_token.dart';

/// Three questions that end in a plan: what the drive is for, which image,
/// and whether the drive holds only that image or several.
///
/// The sentence at the top fills in as the questions are answered. Which
/// answers there are, and which of them an image allows, is decided by the
/// core; the finished plan goes through the core's validator before it
/// reaches the home screen. The drive is not asked about: it is chosen on
/// the home screen, by the user.
class WizardScreen extends StatefulWidget {
  const WizardScreen({super.key});

  @override
  State<WizardScreen> createState() => _WizardScreenState();
}

class _WizardScreenState extends State<WizardScreen> {
  static const _goals = [
    (
      WizardGoal.linux,
      'Try or install Linux',
      'A desktop or server system from the catalog.',
    ),
    (
      WizardGoal.windows,
      'Install Windows',
      'Windows 11, downloaded from Microsoft.',
    ),
    (
      WizardGoal.repair,
      'Repair a computer or rescue files',
      'Tools that start a computer whose own system does not.',
    ),
    (
      WizardGoal.ownFile,
      'Write an image I already have',
      'An ISO or disk image stored on this phone.',
    ),
  ];

  /// The question on screen: 0, 1 or 2.
  int _step = 0;
  WizardGoal? _goal;

  /// The answer to the second question: a catalog image or a file.
  CatalogItem? _item;
  PickedImage? _file;

  /// The answers on offer for the second and third question, once the
  /// core has been asked.
  List<CatalogItem>? _images;
  List<WizardLayout>? _layouts;

  bool _working = false;
  AppFailure? _failure;

  CoreApi get _core => AppScope.of(context).flash.core;

  Future<void> _run(Future<void> Function() action) async {
    if (_working) return;
    setState(() {
      _working = true;
      _failure = null;
    });
    try {
      await action();
    } catch (error) {
      _failure = AppFailure.from(error);
    }
    if (mounted) setState(() => _working = false);
  }

  Future<void> _chooseGoal(WizardGoal goal) => _run(() async {
    final images = await _core.wizardImages(goal);
    _goal = goal;
    _images = images;
    _item = null;
    _file = null;
    _layouts = null;
    _step = 1;
  });

  Future<void> _chooseImage({CatalogItem? item, PickedImage? file}) =>
      _run(() async {
        final layouts = await _core.wizardLayouts(item?.id);
        _item = item;
        _file = file;
        _layouts = layouts;
        _step = 2;
      });

  Future<void> _pickFile() async {
    final flash = AppScope.of(context).flash;
    try {
      final file = await flash.platform.pickImage();
      if (file != null) await _chooseImage(file: file);
    } catch (error) {
      if (mounted) setState(() => _failure = AppFailure.from(error));
    }
  }

  Future<void> _finish(PlanMode mode) => _run(() async {
    final flash = AppScope.of(context).flash;
    final navigator = Navigator.of(context);
    final json = await _core.makePlan(catalogId: _item?.id, mode: mode);
    final plan = await _core.validatePlan(
      json,
      PlanContext(ownFileName: _file?.name, ownFileBytes: _file?.sizeBytes),
    );
    flash.applyPlan(plan, ownFile: _file);
    navigator.pop();
  });

  void _back() {
    if (_step == 0) {
      Navigator.pop(context);
    } else {
      setState(() {
        _step -= 1;
        _failure = null;
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final item = _item;
    final imageName = item != null
        ? '${item.name} ${item.version}'
        : _file?.name;
    final question = switch (_step) {
      0 => 'What is the drive for?',
      1 when _goal == WizardGoal.ownFile => 'Which file?',
      1 => 'Which one?',
      _ => 'Only this, or several on one drive?',
    };

    return PopScope(
      canPop: _step == 0,
      onPopInvokedWithResult: (didPop, _) {
        if (!didPop) _back();
      },
      child: Scaffold(
        body: SafeArea(
          child: SingleChildScrollView(
            padding: const EdgeInsets.fromLTRB(20, 4, 20, 24),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                Row(
                  children: [
                    IconButton(
                      tooltip: 'Back',
                      onPressed: _back,
                      icon: const Icon(Icons.arrow_back),
                    ),
                    const SizedBox(width: 4),
                    const Expanded(child: ScreenLabel('Three questions')),
                  ],
                ),
                const SizedBox(height: 12),
                // The plan so far. An answered part can be tapped to go
                // back to its question; the drive is not part of a plan.
                PlanSentenceView(
                  sentence: PlanSentence(imageName: imageName),
                  imageState: imageName == null
                      ? TokenState.empty
                      : TokenState.accepted,
                  driveState: TokenState.empty,
                  onImageTap: _step == 2
                      ? () => setState(() => _step = 1)
                      : null,
                  onDriveTap: null,
                  onModeTap: null,
                ),
                const SizedBox(height: 8),
                Text(
                  'You choose the drive yourself, after the questions.',
                  style: theme.textTheme.bodyMedium?.copyWith(
                    color: theme.colorScheme.onSurfaceVariant,
                  ),
                ),
                const SizedBox(height: 28),
                Text('Question ${_step + 1} of 3', style: factStyle(context)),
                const SizedBox(height: 4),
                Semantics(
                  header: true,
                  child: Text(question, style: theme.textTheme.headlineSmall),
                ),
                const SizedBox(height: 16),
                if (_failure != null) ...[
                  Notice.failure(_failure!),
                  const SizedBox(height: 16),
                ],
                ...switch (_step) {
                  0 => [
                    for (final (goal, title, detail) in _goals)
                      _Answer(
                        title: title,
                        detail: detail,
                        onTap: _working ? null : () => _chooseGoal(goal),
                      ),
                  ],
                  1 when _goal == WizardGoal.ownFile => [
                    _Answer(
                      title: 'Choose the file',
                      detail:
                          'A hybrid ISO or disk image from this phone\'s '
                          'storage.',
                      onTap: _working ? null : _pickFile,
                    ),
                  ],
                  1 => [
                    for (final image in _images ?? const <CatalogItem>[])
                      _Answer(
                        title: '${image.name} ${image.version}',
                        detail: image.summary,
                        fact: switch ((image.downloaded, image.sizeBytes)) {
                          (final file?, _) =>
                            '${formatBytes(file.bytes)}, on this phone',
                          (null, final size?) =>
                            '${formatBytes(size)} to download',
                          (null, null) => 'size depends on the language',
                        },
                        onTap: _working
                            ? null
                            : () => _chooseImage(item: image),
                      ),
                  ],
                  _ => [
                    for (final layout in _layouts ?? const <WizardLayout>[])
                      _Answer(
                        title: layout.title,
                        detail: layout.detail,
                        onTap: layout.allowed && !_working
                            ? () => _finish(layout.mode)
                            : null,
                      ),
                  ],
                },
              ],
            ),
          ),
        ),
      ),
    );
  }
}

/// One answer to a question, as a large tappable row.
class _Answer extends StatelessWidget {
  const _Answer({
    required this.title,
    required this.detail,
    required this.onTap,
    this.fact,
  });

  final String title;
  final String detail;

  /// A size or similar, shown under the detail.
  final String? fact;

  /// Null for an answer that is not open.
  final VoidCallback? onTap;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return Padding(
      padding: const EdgeInsets.only(bottom: 8),
      child: Material(
        color: theme.colorScheme.surfaceContainerHigh,
        borderRadius: BorderRadius.circular(16),
        clipBehavior: Clip.antiAlias,
        child: ListTile(
          minTileHeight: 64,
          enabled: onTap != null,
          contentPadding: const EdgeInsets.fromLTRB(16, 8, 16, 8),
          title: Text(title, style: theme.textTheme.titleMedium),
          subtitle: Padding(
            padding: const EdgeInsets.only(top: 4),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(detail),
                if (fact != null) ...[
                  const SizedBox(height: 4),
                  Text(fact!, style: factStyle(context)),
                ],
              ],
            ),
          ),
          onTap: onTap,
        ),
      ),
    );
  }
}
