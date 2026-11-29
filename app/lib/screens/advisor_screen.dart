import 'package:flutter/material.dart';

import '../core/core_api.dart';
import '../state/app_scope.dart';
import '../state/failure.dart';
import '../theme.dart';
import '../widgets/notice.dart';
import '../widgets/screen_label.dart';

/// The laptop advisor: which key opens the boot menu on which laptop.
///
/// The list is bundled with the app and searched by the core, offline.
/// Every entry is taken from its maker's own pages, which are named under
/// it; what those pages do not say is left out.
class AdvisorScreen extends StatefulWidget {
  const AdvisorScreen({super.key});

  @override
  State<AdvisorScreen> createState() => _AdvisorScreenState();
}

class _AdvisorScreenState extends State<AdvisorScreen> {
  List<LaptopHit>? _hits;
  AppFailure? _failure;
  String _query = '';
  int _search = 0;
  bool _started = false;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (!_started) {
      _started = true;
      _find('');
    }
  }

  Future<void> _find(String query) async {
    final search = ++_search;
    final core = AppScope.of(context).flash.core;
    List<LaptopHit>? hits;
    AppFailure? failure;
    try {
      hits = await core.advisorSearch(query);
    } catch (error) {
      failure = AppFailure.from(error);
    }
    // A later keystroke has started its own search.
    if (!mounted || search != _search) return;
    setState(() {
      _query = query;
      _hits = hits;
      _failure = failure;
    });
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final hits = _hits;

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
                  const Expanded(child: ScreenLabel('Laptop boot keys')),
                ],
              ),
              const SizedBox(height: 12),
              Text(
                'To start a computer from the drive, press its boot-menu key '
                'right after switching it on, then choose the USB drive.',
                style: theme.textTheme.bodyMedium?.copyWith(
                  color: theme.colorScheme.onSurfaceVariant,
                ),
              ),
              const SizedBox(height: 16),
              TextField(
                onChanged: _find,
                textInputAction: TextInputAction.search,
                autocorrect: false,
                decoration: const InputDecoration(
                  labelText: 'Make or model',
                  hintText: 'ThinkPad, Dell XPS, Surface',
                  prefixIcon: Icon(Icons.search),
                  border: OutlineInputBorder(),
                ),
              ),
              if (_failure != null) ...[
                const SizedBox(height: 16),
                Notice.failure(_failure!),
              ],
              if (hits != null && hits.isEmpty) ...[
                const SizedBox(height: 16),
                Notice(
                  tone: NoticeTone.neutral,
                  icon: Icons.search_off,
                  title: 'Nothing in the list matches "$_query"',
                  body:
                      'The list is short on purpose: it holds only what '
                      'makers say on their own pages. Look for "boot menu" '
                      'in the laptop\'s manual or on its maker\'s support '
                      'site.',
                ),
              ],
              for (final hit in hits ?? const <LaptopHit>[]) _Laptop(hit: hit),
              if (hits != null && hits.isNotEmpty) ...[
                const SizedBox(height: 24),
                Text(
                  'Each entry is taken from the maker\'s pages named under '
                  'it. What those pages do not say is left out, not guessed.',
                  style: theme.textTheme.bodySmall?.copyWith(
                    color: theme.colorScheme.onSurfaceVariant,
                  ),
                ),
              ],
            ],
          ),
        ),
      ),
    );
  }
}

class _Laptop extends StatelessWidget {
  const _Laptop({required this.hit});

  final LaptopHit hit;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    final title = hit.lines.isEmpty
        ? '${hit.maker} laptops'
        : '${hit.maker} ${hit.lines.join(', ')}';
    final facts = [
      ('Boot menu', hit.bootMenu),
      ('Firmware settings', hit.setup),
      ('Secure Boot', hit.secureBoot),
      ('TPM, for Windows 11', hit.tpm),
    ];

    return Padding(
      padding: const EdgeInsets.only(top: 16),
      child: Container(
        padding: const EdgeInsets.all(16),
        decoration: BoxDecoration(
          color: scheme.surfaceContainerHigh,
          borderRadius: BorderRadius.circular(16),
        ),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Semantics(
              header: true,
              child: Text(title, style: theme.textTheme.titleLarge),
            ),
            for (final (label, text) in facts)
              if (text != null) ...[
                const SizedBox(height: 12),
                Text(
                  label,
                  style: theme.textTheme.labelLarge?.copyWith(
                    color: scheme.primary,
                  ),
                ),
                const SizedBox(height: 2),
                Text(text, style: theme.textTheme.bodyLarge),
              ],
            for (final note in hit.notes) ...[
              const SizedBox(height: 12),
              Text(
                note,
                style: theme.textTheme.bodyMedium?.copyWith(
                  color: scheme.onSurfaceVariant,
                ),
              ),
            ],
            const SizedBox(height: 12),
            Text(
              'From ${hit.maker}\'s own pages:',
              style: theme.textTheme.bodySmall?.copyWith(
                color: scheme.onSurfaceVariant,
              ),
            ),
            // Selectable, so an address can be copied into a browser.
            for (final source in hit.sources)
              SelectableText(
                source,
                style: factStyle(context).copyWith(fontSize: 11),
              ),
          ],
        ),
      ),
    );
  }
}
