// SPDX-License-Identifier: MIT

import 'package:material_ui/material_ui.dart';
import 'package:intl/intl.dart';

import '../../daemon_client/daemon_client.dart';
import '../chat/chat_screen.dart';
import '../data/daemon_vault_ports.dart' show saveSessionJsonl;

final DateFormat _sessionDateFormat = DateFormat('MMM d, yyyy HH:mm');

/// Read a wire timestamp (ms epoch) defensively: anything other than a
/// positive number is treated as absent rather than failing the build.
DateTime? _sessionTimestamp(Map<String, dynamic> session, String key) {
  final value = session[key];
  if (value is! num) return null;
  // toInt() throws on NaN/Infinity, which can arrive from a malformed wire
  // reply; reject those before converting.
  if (value is double && !value.isFinite) return null;
  final milliseconds = value.toInt();
  if (milliseconds <= 0) return null;
  try {
    return DateTime.fromMillisecondsSinceEpoch(milliseconds);
  } catch (_) {
    return null;
  }
}

String _sessionSubtitle(Map<String, dynamic> session) {
  final created = _sessionTimestamp(session, 'created_at');
  final updated = _sessionTimestamp(session, 'updated_at');
  if (created == null && updated == null) {
    return session['id']?.toString() ?? '';
  }
  return <String>[
    if (created != null) _sessionDateFormat.format(created),
    if (updated != null) 'Last active ${_sessionDateFormat.format(updated)}',
  ].join('\n');
}

class SessionsScreen extends StatelessWidget {
  const SessionsScreen({super.key, required this.client});
  final DaemonClient client;

  @override
  Widget build(BuildContext context) =>
      _SessionsBody(key: ObjectKey(client), client: client);
}

class _SessionsBody extends StatefulWidget {
  const _SessionsBody({required super.key, required this.client});
  final DaemonClient client;

  @override
  State<_SessionsBody> createState() => _SessionsScreenState();
}

class _SessionsScreenState extends State<_SessionsBody> {
  final TextEditingController _importController = TextEditingController();
  final TextEditingController _filterController = TextEditingController();
  CoreStatus? _core;
  Map<String, dynamic>? _vault;
  List<Map<String, dynamic>> _sessions = const <Map<String, dynamic>>[];
  Object? _sessionCursor;
  bool _sessionsTruncated = false;
  bool _loading = false;
  bool _loadingMore = false;
  int _loadGeneration = 0;
  bool _busy = false;
  String? _error;
  String? _status;

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void dispose() {
    _importController.dispose();
    _filterController.dispose();
    super.dispose();
  }

  Future<void> _load() async {
    final generation = ++_loadGeneration;
    setState(() {
      _loadingMore = false;
      _loading = true;
      _error = null;
    });
    try {
      final core = await widget.client.probeCoreStatus();
      if (!mounted || generation != _loadGeneration) return;
      final vault = await widget.client.vaultStatus();
      if (!mounted || generation != _loadGeneration) return;
      final page = await widget.client.sessionsListPage();
      if (!mounted || generation != _loadGeneration) return;
      setState(() {
        _core = core;
        _vault = vault;
        _sessions = page.items.toList();
        _sessionsTruncated = page.truncated;
        _sessionCursor = page.nextCursor;
      });
    } on DaemonClientException catch (e) {
      if (mounted && generation == _loadGeneration) {
        setState(() => _error = e.message);
      }
    } finally {
      if (mounted && generation == _loadGeneration) {
        setState(() => _loading = false);
      }
    }
  }

  Future<void> _loadMore() async {
    final cursor = _sessionCursor;
    final generation = _loadGeneration;
    if (cursor == null || _busy || _loading || _loadingMore) return;
    setState(() {
      _loadingMore = true;
      _error = null;
    });
    try {
      final page = await widget.client.sessionsListPage(cursor: cursor);
      if (!mounted || generation != _loadGeneration) return;
      setState(() {
        _sessionsTruncated = page.truncated;
        _sessionCursor = page.nextCursor;
        _sessions.addAll(page.items);
      });
    } on DaemonClientException catch (e) {
      if (mounted && generation == _loadGeneration) {
        setState(() => _error = e.message);
      }
    } finally {
      if (mounted && generation == _loadGeneration) {
        setState(() => _loadingMore = false);
      }
    }
  }

  Future<void> _runAction<T>(
    Future<T> Function() request,
    void Function(T result) apply, {
    bool Function(T result)? shouldRefresh,
  }) async {
    setState(() {
      _busy = true;
      _error = null;
      _status = null;
    });
    try {
      final result = await request();
      if (!mounted) return;
      setState(() => apply(result));
      if (shouldRefresh?.call(result) ?? true) await _load();
    } on DaemonClientException catch (e) {
      if (mounted) setState(() => _error = e.message);
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _export(String id) => _runAction(
    () => saveSessionJsonl(widget.client, id, isMounted: () => mounted),
    (result) {
      if (result.status != null) _status = result.status;
      if (result.error != null) _error = result.error;
    },
    shouldRefresh: (_) => false,
  );

  Future<void> _delete(String id) async {
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (BuildContext context) => AlertDialog(
        title: const Text('Delete session?'),
        content: Text(
          'Delete "$id" and all of its messages? This cannot be undone.',
        ),
        actions: <Widget>[
          TextButton(
            onPressed: () => Navigator.of(context).pop(false),
            child: const Text('Cancel'),
          ),
          FilledButton(
            onPressed: () => Navigator.of(context).pop(true),
            child: const Text('Delete'),
          ),
        ],
      ),
    );
    if (!mounted || confirmed != true) return;

    await _runAction(() => widget.client.sessionsDelete(id), (deleted) {
      // Remove stale rows even if the subsequent refresh fails.
      _sessions.removeWhere((session) => session['id'] == id);
      _status = deleted ? 'Deleted session $id' : 'Session $id was already gone';
    });
  }

  Future<void> _fork(String id) => _runAction(
    () => widget.client.sessionsFork(id),
    (newId) => _status = 'Forked session $id into $newId',
  );

  Future<void> _activate(String id) => _runAction(
    () => widget.client.sessionsActivate(id),
    (activeId) => _status = 'Activated session $activeId',
    shouldRefresh: (_) => false,
  );

  Future<void> _autoTitle(String id) => _runAction(
    () => widget.client.autoTitle(id),
    (title) => _status = 'Auto-titled session $id: $title',
  );

  Future<void> _setUniverse(String id) async {
    final controller = TextEditingController();
    final universeId = await showDialog<String>(
      context: context,
      builder: (BuildContext context) => AlertDialog(
        title: const Text('Set universe'),
        content: TextField(
          controller: controller,
          decoration: const InputDecoration(labelText: 'Universe id'),
          autofocus: true,
        ),
        actions: <Widget>[
          TextButton(
            onPressed: () => Navigator.of(context).pop(),
            child: const Text('Cancel'),
          ),
          FilledButton(
            onPressed: () => Navigator.of(context).pop(controller.text),
            child: const Text('Set'),
          ),
        ],
      ),
    );
    if (!mounted || universeId == null) return;

    await _runAction(
      () => widget.client.sessionsUniverseSet(id, universeId.trim()),
      (applied) => _status = 'Set universe for $id: $applied',
    );
  }

  Future<void> _import() async {
    final jsonl = _importController.text;
    if (jsonl.trim().isEmpty) return;
    await _runAction(
      () => widget.client.sessionsImport(jsonl),
      (result) {
        final revision = result.revision?.toString() ?? '?';
        _status = result.status == 'applied'
            ? 'Imported snapshot (revision $revision)'
            : 'Snapshot not applied (${result.status}, revision $revision)';
      },
      shouldRefresh: (result) => result.status == 'applied',
    );
  }

  String get _query => _filterController.text.trim().toLowerCase();
  List<Map<String, dynamic>> get _visibleSessions => _query.isEmpty
      ? _sessions
      : _sessions
            .where(
              (s) =>
                  ((s['title'] as String?) ?? '').toLowerCase().contains(
                    _query,
                  ) ||
                  ((s['id'] as String?) ?? '').toLowerCase().contains(_query),
            )
            .toList(growable: false);

  Future<void> _openChat({String? initialSessionId}) async {
    final client = widget.client;
    await Navigator.of(context).push<void>(
      MaterialPageRoute<void>(
        builder: (_) => ChatScreen(
          client: client,
          initialSessionId: initialSessionId,
        ),
      ),
    );
    if (mounted) await _load();
  }

  @override
  Widget build(BuildContext context) {
    final chats = (_vault?['stats'] is Map<String, dynamic>)
        ? (_vault!['stats'] as Map<String, dynamic>)['chats']
        : null;
    return Scaffold(
      appBar: AppBar(
        title: const Text('Sessions'),
        actions: <Widget>[
          IconButton(
            key: const Key('sessions-new-chat'),
            icon: const Icon(Icons.add_comment),
            tooltip: 'Start new chat',
            onPressed: _busy ? null : _openChat,
          ),
        ],
      ),
      body: _busy || _loading
          ? const Center(child: CircularProgressIndicator())
          : RefreshIndicator(
              onRefresh: _load,
              child: ListView(
                padding: const EdgeInsets.all(16),
                children: <Widget>[
                  if (_error != null)
                    Text(
                      _error!,
                      style: TextStyle(
                        color: Theme.of(context).colorScheme.error,
                      ),
                    ),
                  if (_status != null) Text(_status!),
                  TextField(
                    key: const Key('sessions-filter'),
                    controller: _filterController,
                    decoration: const InputDecoration(
                      labelText: 'Filter sessions',
                    ),
                    onChanged: (_) => setState(() {}),
                  ),
                  ListTile(
                    title: const Text('Session count (core)'),
                    trailing: Text(_core?.sessionCount.toString() ?? '—'),
                  ),
                  ListTile(
                    title: const Text('Message count (core)'),
                    trailing: Text(_core?.messageCount.toString() ?? '—'),
                  ),
                  if (chats is Map<String, dynamic>) ...<Widget>[
                    ListTile(
                      title: const Text('Chat sessions (vault)'),
                      trailing: Text(chats['sessions']?.toString() ?? '—'),
                    ),
                    ListTile(
                      title: const Text('Chat messages (vault)'),
                      trailing: Text(chats['messages']?.toString() ?? '—'),
                    ),
                  ],
                  TextField(
                    controller: _importController,
                    decoration: const InputDecoration(
                      labelText: 'JSONL snapshot',
                    ),
                    maxLines: 3,
                  ),
                  FilledButton(onPressed: _import, child: const Text('Import')),
                  const ListTile(title: Text('Sessions'), dense: true),
                  if (_sessionsTruncated)
                    TextButton(
                      key: const Key('sessions-load-more'),
                      onPressed: _busy || _loadingMore ? null : _loadMore,
                      child: Text(
                        _loadingMore ? 'Loading more…' : 'Load more sessions',
                      ),
                    ),
                  if (_visibleSessions.isEmpty)
                    ListTile(
                      title: Text(
                        _sessions.isEmpty
                            ? 'No sessions'
                            : 'No sessions match the filter',
                      ),
                      dense: true,
                    )
                  else
                    for (final s in _visibleSessions)
                      ListTile(
                        title: Text(
                          (s['title'] as String?) ?? (s['id'] as String?) ?? '',
                        ),
                        subtitle: Text(_sessionSubtitle(s)),
                        // Opening a session replays its persisted turns via
                        // chat.history on the chat screen.
                        onTap: () => _openChat(
                          initialSessionId: (s['id'] as String?) ?? '',
                        ),
                        trailing: Row(
                          mainAxisSize: MainAxisSize.min,
                          children: <Widget>[
                            IconButton(
                              icon: const Icon(Icons.auto_fix_high),
                              tooltip: 'Auto-title session',
                              onPressed: () =>
                                  _autoTitle((s['id'] as String?) ?? ''),
                            ),
                            IconButton(
                              icon: const Icon(Icons.public),
                              tooltip: 'Set universe',
                              onPressed: () =>
                                  _setUniverse((s['id'] as String?) ?? ''),
                            ),
                            IconButton(
                              icon: const Icon(Icons.call_split),
                              tooltip: 'Fork session',
                              onPressed: () =>
                                  _fork((s['id'] as String?) ?? ''),
                            ),
                            IconButton(
                              icon: const Icon(Icons.play_arrow),
                              tooltip: 'Activate session',
                              onPressed: () =>
                                  _activate((s['id'] as String?) ?? ''),
                            ),
                            IconButton(
                              icon: const Icon(Icons.download),
                              tooltip: 'Export session as JSONL',
                              onPressed: () =>
                                  _export((s['id'] as String?) ?? ''),
                            ),
                            IconButton(
                              icon: const Icon(Icons.delete),
                              tooltip: 'Delete session',
                              onPressed: () =>
                                  _delete((s['id'] as String?) ?? ''),
                            ),
                          ],
                        ),
                      ),
                ],
              ),
            ),
    );
  }
}
