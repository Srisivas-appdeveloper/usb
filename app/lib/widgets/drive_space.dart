import 'package:flutter/material.dart';

import '../core/core_api.dart';
import '../format.dart';
import '../theme.dart';
import 'notice.dart';

/// How the space of a multiboot drive divides: the images in its images
/// folder, everything else that is on it, and what is free.
class DriveSpace extends StatelessWidget {
  const DriveSpace({super.key, required this.library});

  final Library library;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    final parts = [
      (
        'Images in the ${library.folder} folder',
        library.imagesBytes,
        scheme.primary,
      ),
      ('Other files', library.otherBytes, scheme.onSurfaceVariant),
      if (library.lostBytes > 0)
        ('Lost, belongs to no file', library.lostBytes, scheme.error),
      ('Free', library.freeBytes, scheme.surfaceContainerHighest),
    ];

    final bar = Semantics(
      container: true,
      label: [
        for (final (label, bytes, _) in parts) '$label: ${formatBytes(bytes)}',
      ].join(', '),
      child: ExcludeSemantics(
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            ClipRRect(
              borderRadius: BorderRadius.circular(6),
              child: SizedBox(
                height: 12,
                child: Row(
                  children: [
                    for (final (_, bytes, color) in parts)
                      if (bytes > 0)
                        Expanded(
                          flex: bytes,
                          child: Container(
                            margin: const EdgeInsets.only(right: 2),
                            color: color,
                          ),
                        ),
                  ],
                ),
              ),
            ),
            const SizedBox(height: 8),
            for (final (label, bytes, color) in parts)
              Padding(
                padding: const EdgeInsets.symmetric(vertical: 2),
                child: Row(
                  children: [
                    Container(
                      width: 12,
                      height: 12,
                      decoration: BoxDecoration(
                        color: color,
                        borderRadius: BorderRadius.circular(3),
                        border: Border.all(color: scheme.outlineVariant),
                      ),
                    ),
                    const SizedBox(width: 8),
                    Expanded(
                      child: Text(label, style: theme.textTheme.bodyMedium),
                    ),
                    const SizedBox(width: 8),
                    Text(formatBytes(bytes), style: factStyle(context)),
                  ],
                ),
              ),
          ],
        ),
      ),
    );
    if (library.lostNotice == null) return bar;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        bar,
        const SizedBox(height: 12),
        Notice(
          tone: NoticeTone.neutral,
          icon: Icons.info_outline,
          title: 'Some space on this drive is lost',
          body: library.lostNotice!,
        ),
      ],
    );
  }
}
