import 'package:flutter/material.dart';

import '../plan/plan_sentence.dart';
import 'sentence_token.dart';

/// The plan written out as one sentence whose parts are tappable.
class PlanSentenceView extends StatelessWidget {
  const PlanSentenceView({
    super.key,
    required this.sentence,
    required this.imageState,
    required this.driveState,
    required this.onImageTap,
    required this.onDriveTap,
    required this.onModeTap,
  });

  final PlanSentence sentence;
  final TokenState imageState;
  final TokenState driveState;
  final VoidCallback? onImageTap;
  final VoidCallback? onDriveTap;
  final VoidCallback? onModeTap;

  @override
  Widget build(BuildContext context) {
    final style = Theme.of(context).textTheme.headlineLarge;

    // Each word is its own child so the sentence wraps like text around
    // the tokens. Screen readers get the sentence once, as a whole, and
    // then the tokens as buttons.
    List<Widget> words(String text) => [
      for (final word in text.split(' '))
        ExcludeSemantics(child: Text(word, style: style)),
    ];

    return Semantics(
      container: true,
      explicitChildNodes: true,
      header: true,
      label: sentence.spoken,
      child: Wrap(
        spacing: 10,
        runSpacing: 6,
        crossAxisAlignment: WrapCrossAlignment.center,
        children: [
          ...words(sentence.opening),
          SentenceToken(
            key: const ValueKey('token-image'),
            label: sentence.imageName ?? PlanSentence.imagePlaceholder,
            semanticLabel: 'Image: ${sentence.imageName ?? 'not chosen'}',
            state: imageState,
            onTap: onImageTap,
          ),
          ...words('on'),
          SentenceToken(
            key: const ValueKey('token-drive'),
            label: sentence.driveName ?? PlanSentence.drivePlaceholder,
            semanticLabel: 'USB drive: ${sentence.driveName ?? 'not chosen'}',
            state: driveState,
            onTap: onDriveTap,
          ),
          if (sentence.resuming)
            ...words('where it stopped.')
          else ...[
            ...words('as'),
            // The sentence ends on this token, so it carries no full stop
            // that could wrap onto a line of its own.
            SentenceToken(
              key: const ValueKey('token-mode'),
              label: sentence.mode?.phrase ?? PlanSentence.modePlaceholder,
              semanticLabel:
                  'Kind of drive: ${sentence.mode?.phrase ?? 'not chosen'}',
              state: sentence.mode == null
                  ? TokenState.empty
                  : TokenState.accepted,
              onTap: onModeTap,
            ),
          ],
        ],
      ),
    );
  }
}
