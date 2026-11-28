import 'package:flutter/material.dart';

import '../core/core_api.dart';
import '../format.dart';
import '../platform/platform_bridge.dart';
import '../state/app_scope.dart';
import '../state/download_controller.dart';
import '../theme.dart';
import '../widgets/notice.dart';
import '../widgets/screen_label.dart';

/// The images BootPilot can download, what is on the phone already, and
/// the download in progress.
class CatalogScreen extends StatelessWidget {
  const CatalogScreen({super.key});

  static const _sections = [
    (CatalogKind.linux, 'Linux'),
    (CatalogKind.rescue, 'Repair and tools'),
    (CatalogKind.windows, 'Windows'),
  ];

  /// Makes a downloaded image the image of the plan and goes back.
  static void _use(BuildContext context, CatalogItem item) {
    final file = item.downloaded!;
    final scope = AppScope.of(context);
    scope.flash.useImage(
      PickedImage(
        uri: file.uri,
        name: file.name,
        sizeBytes: file.bytes,
        allowsRaw: item.allowsRaw,
        allowsMultiboot: item.allowsMultiboot,
      ),
    );
    scope.downloads.dismiss();
    Navigator.pop(context);
  }

  @override
  Widget build(BuildContext context) {
    final downloads = AppScope.of(context).downloads;
    return ListenableBuilder(
      listenable: downloads,
      builder: (context, _) {
        final theme = Theme.of(context);
        final items = downloads.items;
        return Scaffold(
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
                        onPressed: () => Navigator.pop(context),
                        icon: const Icon(Icons.arrow_back),
                      ),
                      const SizedBox(width: 4),
                      const ScreenLabel('Catalog'),
                    ],
                  ),
                  const SizedBox(height: 12),
                  Text(
                    'Every download is checked against the SHA-256 its '
                    'publisher lists before it can be used.',
                    style: theme.textTheme.bodyMedium?.copyWith(
                      color: theme.colorScheme.onSurfaceVariant,
                    ),
                  ),
                  if (downloads.failure != null) ...[
                    const SizedBox(height: 16),
                    Notice.failure(downloads.failure!),
                  ],
                  if (downloads.downloadId != null &&
                      !downloads.ventoyActive) ...[
                    const SizedBox(height: 16),
                    DownloadStatus(downloads: downloads),
                  ],
                  if (items == null)
                    const Padding(
                      padding: EdgeInsets.all(32),
                      child: Center(child: CircularProgressIndicator()),
                    )
                  else
                    for (final (kind, title) in _sections)
                      if (items.any((item) => item.kind == kind)) ...[
                        const SizedBox(height: 28),
                        Semantics(
                          header: true,
                          child: Text(title, style: theme.textTheme.titleLarge),
                        ),
                        for (final item in items.where(
                          (item) => item.kind == kind,
                        ))
                          _CatalogEntry(
                            item: item,
                            downloads: downloads,
                            onUse: () => _use(context, item),
                          ),
                      ],
                ],
              ),
            ),
          ),
        );
      },
    );
  }
}

/// The download in progress or its result: what it is, how far it is, and
/// how to stop it.
class DownloadStatus extends StatelessWidget {
  const DownloadStatus({super.key, required this.downloads});

  final DownloadController downloads;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    final event = downloads.event;
    final subject = downloads.subject ?? 'The download';

    if (event?.state == DownloadState.failed) {
      final error = event!.error;
      return Notice(
        tone: NoticeTone.error,
        icon: Icons.error_outline,
        title: '$subject was not downloaded',
        body: error == null
            ? 'Start the download again.'
            : '${error.detail}. ${error.hint}',
      );
    }
    if (event?.state == DownloadState.cancelled) {
      return Notice(
        tone: NoticeTone.neutral,
        icon: Icons.cancel_outlined,
        title: '$subject: download cancelled',
        body: 'What had been downloaded was deleted.',
      );
    }
    if (event?.state == DownloadState.done) {
      return Notice(
        tone: NoticeTone.success,
        icon: Icons.verified_outlined,
        title: '$subject is downloaded and verified',
        body: event!.message ?? 'Its SHA-256 matches.',
      );
    }

    final verifying = event?.state == DownloadState.verifying;
    final total = event?.bytesTotal ?? 0;
    final done = event?.bytesDone ?? 0;
    final facts = [
      if (total > 0)
        '${formatBytes(done)} of ${formatBytes(total)}'
      else if (done > 0)
        formatBytes(done),
      if (!verifying && (event?.speedBps ?? 0) > 0)
        formatSpeed(event!.speedBps),
      if (event?.etaS != null) formatRemaining(event!.etaS!),
    ];

    return Container(
      padding: const EdgeInsets.all(16),
      decoration: BoxDecoration(
        color: scheme.surfaceContainerHigh,
        borderRadius: BorderRadius.circular(16),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Text(
            verifying ? 'Checking $subject' : 'Downloading $subject',
            style: theme.textTheme.titleSmall,
          ),
          const SizedBox(height: 12),
          Semantics(
            label: verifying ? 'Checked' : 'Downloaded',
            value: total > 0 ? '${(100 * done / total).floor()}%' : null,
            child: ClipRRect(
              borderRadius: BorderRadius.circular(4),
              child: LinearProgressIndicator(
                minHeight: 8,
                value: total > 0 ? done / total : null,
              ),
            ),
          ),
          if (facts.isNotEmpty) ...[
            const SizedBox(height: 8),
            Text(facts.join(' · '), style: factStyle(context)),
          ],
          if (event?.message != null) ...[
            const SizedBox(height: 8),
            Text(event!.message!, style: theme.textTheme.bodySmall),
          ],
          const SizedBox(height: 8),
          Align(
            alignment: Alignment.centerRight,
            child: TextButton(
              onPressed: downloads.cancel,
              child: const Text('Cancel download'),
            ),
          ),
        ],
      ),
    );
  }
}

class _CatalogEntry extends StatelessWidget {
  const _CatalogEntry({
    required this.item,
    required this.downloads,
    required this.onUse,
  });

  final CatalogItem item;
  final DownloadController downloads;
  final VoidCallback onUse;

  Future<void> _confirmDelete(BuildContext context, String fileName) async {
    final delete = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: const Text('Delete this download?'),
        content: Text('$fileName will be removed from this phone.'),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(context, false),
            child: const Text('Keep'),
          ),
          FilledButton(
            onPressed: () => Navigator.pop(context, true),
            child: const Text('Delete'),
          ),
        ],
      ),
    );
    if (delete == true) await downloads.delete(fileName);
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    final file = item.downloaded;
    final partial = item.partialBytes;
    final size = item.sizeBytes;
    final title = '${item.name} ${item.version}';
    final active =
        downloads.activeEntryId == item.id &&
        downloads.busy &&
        downloads.downloadId != null;

    final only = switch ((item.allowsRaw, item.allowsMultiboot)) {
      (true, false) => 'Only as a single bootable drive.',
      (false, true) => 'Only on a multiboot drive.',
      _ => null,
    };
    final facts = [
      if (file != null)
        '${formatBytes(file.bytes)}, on this phone'
      else if (partial != null && size != null)
        '${formatBytes(partial)} of ${formatBytes(size)} on this phone'
      else if (size != null)
        formatBytes(size)
      else
        'size depends on the language',
    ];

    return Padding(
      padding: const EdgeInsets.only(top: 20),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(title, style: theme.textTheme.titleMedium),
          const SizedBox(height: 2),
          Text(
            [item.summary, ?only].join(' '),
            style: theme.textTheme.bodyMedium?.copyWith(
              color: scheme.onSurfaceVariant,
            ),
          ),
          const SizedBox(height: 4),
          Text(facts.join(' · '), style: factStyle(context)),
          Text(
            item.license,
            style: theme.textTheme.bodySmall?.copyWith(
              color: scheme.onSurfaceVariant,
            ),
          ),
          const SizedBox(height: 8),
          // The button's label wraps at large text sizes instead of
          // pushing the delete button off the screen.
          Row(
            children: [
              Flexible(
                child: file != null
                    ? FilledButton(
                        onPressed: onUse,
                        child: Semantics(
                          label: 'Use $title',
                          child: const ExcludeSemantics(child: Text('Use')),
                        ),
                      )
                    : FilledButton.tonal(
                        onPressed: downloads.busy
                            ? null
                            : () => downloads.download(item),
                        child: Semantics(
                          label: switch ((active, item.capturePage, partial)) {
                            (true, _, _) => 'Downloading $title',
                            (_, != null, _) => 'Get $title from Microsoft',
                            (_, _, != null) => 'Continue downloading $title',
                            _ => 'Download $title',
                          },
                          child: ExcludeSemantics(
                            child: Text(switch ((
                              active,
                              item.capturePage,
                              partial,
                            )) {
                              (true, _, _) => 'Downloading',
                              (_, != null, _) => 'Get from Microsoft',
                              (_, _, != null) => 'Continue download',
                              _ => 'Download',
                            }),
                          ),
                        ),
                      ),
              ),
              if ((file != null || partial != null) && !active) ...[
                const SizedBox(width: 4),
                IconButton(
                  tooltip: 'Delete the download of $title',
                  onPressed: downloads.busy
                      ? null
                      : () => _confirmDelete(
                          context,
                          file?.name ?? item.fileName!,
                        ),
                  icon: const Icon(Icons.delete_outline),
                ),
              ],
            ],
          ),
        ],
      ),
    );
  }
}
