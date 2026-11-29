import 'dart:async';

import 'package:flutter/foundation.dart';

import '../core/core_api.dart';
import '../platform/platform_bridge.dart';
import 'failure.dart';

/// Owns the catalog and the download in progress.
///
/// One download runs at a time. It keeps running in the core when the
/// screens that show it are closed, so everything here can be picked up
/// again from the core's latest event.
class DownloadController extends ChangeNotifier {
  DownloadController({required this.core, required this.platform});

  final CoreApi core;
  final PlatformBridge platform;

  StreamSubscription<DownloadEvent>? _events;

  /// The catalog, or null until it has been read.
  List<CatalogItem>? items;

  /// The Ventoy release, if it is on the phone.
  DownloadedFile? ventoy;

  /// The download on screen: running, or ended and not yet replaced.
  String? downloadId;
  DownloadEvent? event;

  /// What is being downloaded, in words: an entry's name, or Ventoy.
  String? subject;

  bool starting = false;

  /// Why the last action here failed. A failed download reports through
  /// [event] instead.
  AppFailure? failure;

  bool get busy =>
      starting || (downloadId != null && !(event?.state.isTerminal ?? false));

  /// The entry [downloadId] belongs to, if that is known.
  String? _entryId;
  String? get activeEntryId => _entryId;

  /// Whether the download on screen is the Ventoy release, which is shown
  /// where Ventoy is asked for and not among the images.
  bool get ventoyActive =>
      downloadId != null && downloadId == core.ventoyRelease().fileName;

  Future<void> init() async {
    await refresh();
    try {
      final latest = await core.latestDownload();
      if (latest != null && !latest.state.isTerminal) {
        final item = items
            ?.where((item) => item.fileName == latest.downloadId)
            .firstOrNull;
        subject = switch (item) {
          final item? => '${item.name} ${item.version}',
          null when latest.downloadId == core.ventoyRelease().fileName =>
            'Ventoy ${core.ventoyRelease().version}',
          // A file whose name is only known from its captured link.
          null => latest.downloadId,
        };
        _attach(latest.downloadId, entryId: item?.id);
      }
    } catch (error) {
      failure = AppFailure.from(error);
    }
    notifyListeners();
  }

  /// Reads the catalog again, with what is on the phone now.
  Future<void> refresh() async {
    try {
      items = await core.catalog();
      ventoy = await core.downloadedVentoy();
    } catch (error) {
      failure = AppFailure.from(error);
    }
    notifyListeners();
  }

  /// Downloads a catalog entry, or continues its unfinished download. For
  /// an entry with a capture page the page is opened first; backing out of
  /// it starts nothing.
  Future<void> download(CatalogItem item) async {
    if (busy) return;
    starting = true;
    failure = null;
    notifyListeners();
    try {
      String? link;
      final page = item.capturePage;
      if (page != null) {
        link = await platform.captureLink(page);
        if (link == null) return;
      }
      await platform.requestNotifications();
      final id = await core.startCatalogDownload(item.id, capturedLink: link);
      subject = '${item.name} ${item.version}';
      _attach(id, entryId: item.id);
      await _keepAlive(id, (item.sizeBytes ?? 0) - (item.partialBytes ?? 0));
    } catch (error) {
      failure = AppFailure.from(error);
    } finally {
      starting = false;
      notifyListeners();
    }
  }

  Future<void> downloadVentoy() async {
    if (busy) return;
    starting = true;
    failure = null;
    notifyListeners();
    try {
      await platform.requestNotifications();
      final id = await core.startVentoyDownload();
      subject = 'Ventoy ${core.ventoyRelease().version}';
      _attach(id, entryId: null);
      await _keepAlive(id, 0);
    } catch (error) {
      failure = AppFailure.from(error);
    } finally {
      starting = false;
      notifyListeners();
    }
  }

  /// Without the keeper Android may stop the app mid-download, so a
  /// download that cannot be kept alive is cancelled rather than left to
  /// it.
  Future<void> _keepAlive(String id, int bytes) async {
    try {
      await platform.startDownloadKeeper(bytes < 0 ? 0 : bytes);
    } catch (_) {
      await core.cancelDownload(id);
      rethrow;
    }
  }

  Future<void> cancel() async {
    final id = downloadId;
    if (id == null) return;
    try {
      await core.cancelDownload(id);
    } catch (error) {
      failure = AppFailure.from(error);
      notifyListeners();
    }
  }

  /// Deletes a downloaded file or an unfinished download.
  Future<void> delete(String fileName) async {
    failure = null;
    try {
      await core.deleteDownload(fileName);
    } catch (error) {
      failure = AppFailure.from(error);
    }
    await refresh();
  }

  /// Forgets a download that has ended, so its result is no longer shown.
  void dismiss() {
    if (busy) return;
    _events?.cancel();
    _events = null;
    downloadId = null;
    event = null;
    subject = null;
    _entryId = null;
    notifyListeners();
  }

  void _attach(String id, {required String? entryId}) {
    _events?.cancel();
    downloadId = id;
    event = null;
    _entryId = entryId;
    _events = core.downloadEvents(id).listen((next) async {
      event = next;
      notifyListeners();
      if (next.state.isTerminal) await refresh();
    });
  }

  @override
  void dispose() {
    _events?.cancel();
    super.dispose();
  }
}
