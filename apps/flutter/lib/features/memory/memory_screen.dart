// SPDX-License-Identifier: MIT
import 'dart:async';
import 'dart:convert';

// ignore: deprecated_member_use — material_ui replacement is not a project dependency.
import 'package:material_ui/material_ui.dart';

import '../../core/async/latest_operation.dart';
import '../../daemon_client/daemon_client.dart';

/// Decoded view of one stored chip payload. Unknown or malformed payloads
/// fall back to showing the raw `chip_json` text.
typedef _ChipView = ({String content, String type});

_ChipView _chipView(String chipJson) {
  try {
    final decoded = jsonDecode(chipJson);
    if (decoded is Map<String, dynamic>) {
      final content = decoded['content'];
      final type = decoded['type'];
      if (content is String && content.trim().isNotEmpty) {
        return (
          content: content,
          type: type is String && type.isNotEmpty ? type : 'flavor',
        );
      }
    }
  } on FormatException {
    // Fall through to the raw payload below.
  }
  return (content: chipJson, type: 'flavor');
}

class _LoadedMemory {
  const _LoadedMemory(
    this.vault,
    this.summaries,
    this.entries,
    this.retrieval,
    this.settings,
    this.events,
    this.chips,
  );

  final Map<String, dynamic> vault;
  final List<Map<String, dynamic>> summaries;
  final List<Map<String, dynamic>> entries;
  final bool retrieval;
  final Map<String, dynamic> settings;
  final List<Map<String, dynamic>> events;
  final List<EchoChipInfo> chips;
}

class MemoryScreen extends StatefulWidget {
  const MemoryScreen({super.key, required this.client});
  final DaemonClient client;

  @override
  State<MemoryScreen> createState() => _MemoryScreenState();
}

class _MemoryScreenState extends State<MemoryScreen> {
  final TextEditingController _appendController = TextEditingController();
  final TextEditingController _searchController = TextEditingController();
  final TextEditingController _characterScopeController = TextEditingController();
  final TextEditingController _universeScopeController = TextEditingController();
  final TextEditingController _retrievalSearchController = TextEditingController();
  String _kindFilter = 'all';
  Map<String, dynamic>? _stats;
  List<Map<String, dynamic>> _summaries = const <Map<String, dynamic>>[];
  final TextEditingController _summaryContentController =
      TextEditingController();
  final TextEditingController _summaryDayController = TextEditingController();
  List<Map<String, dynamic>> _entries = const <Map<String, dynamic>>[];
  List<EchoChipInfo> _chips = const <EchoChipInfo>[];
  final TextEditingController _chipTextController = TextEditingController();
  String _chipType = 'mood';
  List<Map<String, dynamic>> _events = const <Map<String, dynamic>>[];
  List<Map<String, dynamic>> _retrievalResults = const <Map<String, dynamic>>[];
  bool _retrievalAvailable = false;
  bool? _remoteSyncEnabled;
  String? _manifestStatus;
  int _manualBusy = 0;
  String? _error;
  String? _status;
  Timer? _searchDebounce;
  Timer? _scopeDebounce;

  late final LatestOperation<_LoadedMemory?> _loadOperation =
      LatestOperation<_LoadedMemory?>(onBusyChange: _onBusyChange);
  late final LatestOperation<List<Map<String, dynamic>>> _searchOperation =
      LatestOperation<List<Map<String, dynamic>>>(onBusyChange: _onBusyChange);

  /// Busy is derived, never assigned: a manual op finishing cannot clear the
  /// busy state owned by an in-flight helper operation (or vice versa).
  bool get _busy =>
      _manualBusy > 0 || _loadOperation.isBusy || _searchOperation.isBusy;

  void _guardedSetState(void Function() action) {
    _loadOperation.guard(_loadOperation.generation, () => setState(action));
  }

  void _onBusyChange(bool _) => _guardedSetState(() {});

  void _beginManualBusy() {
    _manualBusy++;
    _guardedSetState(() {});
  }

  void _endManualBusy() {
    _manualBusy--;
    _guardedSetState(() {});
  }

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void dispose() {
    _searchDebounce?.cancel();
    _scopeDebounce?.cancel();
    _searchOperation.dispose();
    _loadOperation.dispose();
    _appendController.dispose();
    _searchController.dispose();
    _characterScopeController.dispose();
    _universeScopeController.dispose();
    _retrievalSearchController.dispose();
    _summaryContentController.dispose();
    _summaryDayController.dispose();
    _chipTextController.dispose();
    super.dispose();
  }

  void _scopeChanged(String _) {
    _loadOperation.invalidate();
    _searchOperation.invalidate();
    _scopeDebounce?.cancel();
    setState(() {
      _entries = const [];
      _chips = const [];
    });
    _scopeDebounce = Timer(const Duration(milliseconds: 300), _load);
  }

  Future<void> _load() {
    _scopeDebounce?.cancel();
    return _loadOperation.request(
      () async {
        final character = _characterScopeController.text.trim();
        final universe = _universeScopeController.text.trim();
        final charScope = character.isEmpty ? null : character;
        final univScope = universe.isEmpty ? null : universe;
        final vault = await widget.client.vaultStatus();
        if (vault == null) return null;
        // Each read is a real daemon verb; no data is fabricated client-side.
        final summaries = await widget.client.stmmList(
          characterId: charScope,
          universeId: univScope,
        );
        final entries = await widget.client.journalSearch(
          characterId: charScope,
          universeId: univScope,
        );
        final retrieval = await widget.client.retrievalStatus();
        final settings = await widget.client.settingsGet('general');
        final events = await widget.client.eventLogRecent();
        final chips = await widget.client.echoList(
          character,
          universeId: univScope,
        );
        return _LoadedMemory(
          vault,
          summaries,
          entries,
          retrieval,
          settings,
          events,
          chips,
        );
      },
      onStart: (gen) =>
          _loadOperation.guard(gen, () => setState(() => _error = null)),
      onResult: (loaded, gen) => _loadOperation.guard(gen, () {
        if (loaded == null) {
          setState(() => _error = 'vault.status failed');
          return;
        }
        setState(() {
          _remoteSyncEnabled = loaded.settings['remoteSyncEnabled'] is bool
              ? loaded.settings['remoteSyncEnabled'] as bool
              : false;
          _manifestStatus =
              'Display model manifest is not available from the daemon.';
        });
        setState(() {
          _stats = loaded.vault;
          _summaries = loaded.summaries;
          _entries = loaded.entries;
          _events = loaded.events;
          _chips = loaded.chips;
          _retrievalAvailable = loaded.retrieval;
        });
      }),
      onError: (error, _, gen) {
        if (error is! DaemonClientException) return;
        _loadOperation.guard(gen, () => setState(() => _error = error.message));
      },
    );
  }

  Future<void> _deleteSummary(Map<String, dynamic> summary) async {
    final id = summary['id']?.toString() ?? '';
    final day = summary['day']?.toString() ?? '';
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (BuildContext context) => AlertDialog(
        title: const Text('Delete summary?'),
        content: Text('Delete the summary for $day? This cannot be undone.'),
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
    if (confirmed != true || !mounted) return;
    try {
      final deleted = await widget.client.stmmDelete(id);
      if (!mounted) return;
      setState(() {
        _status = deleted
            ? 'Deleted summary for ${day.isEmpty ? id : day}'
            : 'Summary for ${day.isEmpty ? id : day} was already gone';
      });
      await _load();
    } on DaemonClientException catch (e) {
      if (mounted) setState(() => _error = e.message);
    }
  }

  Future<void> _deleteEntry(Map<String, dynamic> entry) async {
    final id = entry['id']?.toString() ?? '';
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (BuildContext context) => AlertDialog(
        title: const Text('Delete journal entry?'),
        content: Text('Delete journal entry $id? This cannot be undone.'),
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
    if (confirmed != true || !mounted) return;
    try {
      final deleted = await widget.client.journalDelete(id);
      if (!mounted) return;
      setState(() {
        _status = deleted
            ? 'Deleted journal entry $id'
            : 'Journal entry $id was already gone';
      });
      await _load();
    } on DaemonClientException catch (e) {
      if (mounted) setState(() => _error = e.message);
    }
  }

  Future<void> _deleteChip(EchoChipInfo chip) async {
    final view = _chipView(chip.chipJson);
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (BuildContext context) => AlertDialog(
        title: const Text('Delete echo chip?'),
        content: Text('Delete chip "${view.content}"? This cannot be undone.'),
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
    if (confirmed != true || !mounted) return;
    try {
      final deleted = await widget.client.echoDelete(chip.id);
      if (!mounted) return;
      setState(() {
        _status = deleted
            ? 'Deleted echo chip "${view.content}"'
            : 'Echo chip "${view.content}" was already gone';
      });
      await _load();
    } on DaemonClientException catch (e) {
      if (mounted) setState(() => _error = e.message);
    }
  }

  /// Manual chip create: the scope field names the owning character, and the
  /// payload is the minimal `{content, type}` shape the daemon's grounding
  /// reader understands. Synthesis stays in the TS pipeline.
  Future<void> _createChip() async {
    final characterId = _characterScopeController.text.trim();
    final content = _chipTextController.text.trim();
    if (characterId.isEmpty || content.isEmpty) {
      setState(
        () => _error =
            'Enter a character id (scope) and chip text to add a chip.',
      );
      return;
    }
    _beginManualBusy();
    _guardedSetState(() {
      _error = null;
      _status = null;
    });
    try {
      final id = 'flutter-chip-${DateTime.now().microsecondsSinceEpoch}';
      final universeId = _universeScopeController.text.trim();
      await widget.client.echoUpsert(
        id: id,
        characterId: characterId,
        chipJson: jsonEncode(<String, dynamic>{
          'content': content,
          'type': _chipType,
        }),
        universeId: universeId.isEmpty ? null : universeId,
      );
      _guardedSetState(() => _status = 'Echo chip added');
      _chipTextController.clear();
      await _load();
    } on DaemonClientException catch (e) {
      _guardedSetState(() => _error = e.message);
    } finally {
      _endManualBusy();
    }
  }

  Future<void> _rebuild() async {
    _beginManualBusy();
    _guardedSetState(() {
      _error = null;
      _status = null;
    });
    try {
      final character = _characterScopeController.text.trim();
      final universe = _universeScopeController.text.trim();
      final rebuilt = await widget.client.stmmRebuild(
        characterId: character.isEmpty ? null : character,
        universeId: universe.isEmpty ? null : universe,
      );
      await _load();
      _guardedSetState(
        () => _status =
            'Short-term memory rebuilt: '
            '${rebuilt.created} created, '
            '${rebuilt.updated} updated, '
            '${rebuilt.skipped} skipped, '
            '${rebuilt.pruned} pruned',
      );
    } on DaemonClientException catch (e) {
      _guardedSetState(() => _error = e.message);
    } finally {
      _endManualBusy();
    }
  }

  /// Persist a summary block from the explicit form values. Text and day come
  /// from the user's input; the id, token estimate and timestamp are derived
  /// locally for this minimal manual path, and no source session is claimed.
  Future<void> _saveSummary() async {
    final content = _summaryContentController.text.trim();
    final day = _summaryDayController.text.trim();
    if (content.isEmpty || !RegExp(r'^\d{4}-\d{2}-\d{2}$').hasMatch(day)) {
      setState(
        () => _error = 'Enter a summary and a day in YYYY-MM-DD format.',
      );
      return;
    }
    final id = 'flutter-summary-$day-${DateTime.now().microsecondsSinceEpoch}';
    _beginManualBusy();
    _guardedSetState(() {
      _error = null;
      _status = null;
    });
    try {
      final upserted = await widget.client.stmmUpsert(<Map<String, dynamic>>[
        <String, dynamic>{
          'id': id,
          'day': day,
          'content': content,
          'tokenEstimate': (content.length / 4).round(),
          'sourceSessionIds': const <String>[],
          'createdAt': DateTime.now().millisecondsSinceEpoch,
        },
      ]);
      _guardedSetState(() => _status = 'Saved $upserted summary block');
      _summaryContentController.clear();
      await _load();
    } on DaemonClientException catch (e) {
      _guardedSetState(() => _error = e.message);
    } finally {
      _endManualBusy();
    }
  }

  Future<void> _append() async {
    final content = _appendController.text.trim();
    if (content.isEmpty) return;
    _beginManualBusy();
    _guardedSetState(() {
      _error = null;
      _status = null;
    });
    try {
      final id = await widget.client.journalAppend(
        content,
        characterId: _characterScopeController.text.trim().isEmpty
            ? null
            : _characterScopeController.text.trim(),
        universeId: _universeScopeController.text.trim().isEmpty
            ? null
            : _universeScopeController.text.trim(),
      );
      _guardedSetState(() => _status = 'Journal entry $id added');
      _appendController.clear();
      await _load();
    } on DaemonClientException catch (e) {
      _guardedSetState(() => _error = e.message);
    } finally {
      _endManualBusy();
    }
  }

  List<Map<String, dynamic>> get _visibleEntries {
    final q = _searchController.text.trim().toLowerCase();
    return _entries.where((e) {
      final kind = (e['kind'] as String?) ?? 'note';
      if (_kindFilter != 'all' && kind != _kindFilter) return false;
      if (q.isNotEmpty) {
        final content = ((e['content'] as String?) ?? '').toLowerCase();
        if (!content.contains(q)) return false;
      }
      return true;
    }).toList();
  }

  /// Trailing-debounce the search field: typing issues one `journal.search`
  /// with the trimmed query instead of one verb per keystroke.
  void _onSearchChanged(String _) {
    // The typed query is already newer than any in-flight reply, even before
    // the debounce timer issues the next `journal.search`.
    _searchOperation.invalidate();
    _searchDebounce?.cancel();
    _searchDebounce = Timer(const Duration(milliseconds: 300), () {
      _searchDebounce = null;
      if (!_searchOperation.isActive) return;
      _search();
    });
  }

  Future<void> _search() {
    // A pending debounce is superseded by this explicit search.
    _searchDebounce?.cancel();
    return _searchOperation.request(
      // Read the field at execution time: a replay must use the newest query,
      // not the text captured when the request was first queued.
      () => widget.client.journalSearch(
        query: _searchController.text.trim(),
        characterId: _characterScopeController.text.trim().isEmpty
            ? null
            : _characterScopeController.text.trim(),
        universeId: _universeScopeController.text.trim().isEmpty
            ? null
            : _universeScopeController.text.trim(),
      ),
      onStart: (gen) => _searchOperation.guard(
        gen,
        () => setState(() {
          _error = null;
          _status = null;
        }),
      ),
      onResult: (entries, gen) => _searchOperation.guard(gen, () {
        setState(() {
          _entries = entries;
          _status = 'Search complete';
        });
      }),
      onError: (error, _, gen) {
        if (error is! DaemonClientException) return;
        _searchOperation.guard(
          gen,
          () => setState(() => _error = error.message),
        );
      },
    );
  }


  Future<void> _rebuildToday() async {
    _beginManualBusy();
    _guardedSetState(() {
      _error = null;
      _status = null;
    });
    try {
      final rebuilt = await widget.client.stmmRebuildToday();
      await _load();
      _guardedSetState(
        () => _status =
            'Short-term memory rebuilt today: '
            '${rebuilt.created} created, '
            '${rebuilt.updated} updated, '
            '${rebuilt.skipped} skipped, '
            '${rebuilt.pruned} pruned',
      );
    } on DaemonClientException catch (e) {
      _guardedSetState(() => _error = e.message);
    } finally {
      _endManualBusy();
    }
  }

  Future<void> _ensureYesterday() async {
    _beginManualBusy();
    _guardedSetState(() {
      _error = null;
      _status = null;
    });
    try {
      final created = await widget.client.stmmEnsureYesterday();
      await _load();
      _guardedSetState(
        () => _status = created
            ? 'Created yesterday summary'
            : 'Yesterday summary already exists',
      );
    } on DaemonClientException catch (e) {
      _guardedSetState(() => _error = e.message);
    } finally {
      _endManualBusy();
    }
  }

  Future<void> _retrievalSearch() async {
    final query = _retrievalSearchController.text.trim();
    _beginManualBusy();
    _guardedSetState(() {
      _error = null;
      _status = null;
    });
    try {
      final results = await widget.client.retrievalSearch(query);
      if (!mounted) return;
      _guardedSetState(() {
        _retrievalResults = results;
        _status = 'Retrieval search complete';
      });
    } on DaemonClientException catch (e) {
      _guardedSetState(() => _error = e.message);
    } finally {
      _endManualBusy();
    }
  }

  @override
  Widget build(BuildContext context) {
    final mem = (_stats?['stats'] is Map<String, dynamic>)
        ? (_stats!['stats'] as Map<String, dynamic>)['memory']
        : null;
    return Scaffold(
      appBar: AppBar(
        title: const Text('Memory'),
        actions: <Widget>[
          IconButton(
            onPressed: _busy ? null : _rebuild,
            icon: const Icon(Icons.build),
            tooltip: 'Rebuild short-term memory',
          ),
        ],
      ),
      body: RefreshIndicator(
        onRefresh: _load,
        child: SingleChildScrollView(
          padding: const EdgeInsets.all(16),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: <Widget>[
            // Busy shows an inline spinner so the search field stays
            // mounted (and focused) across a search round-trip.
            if (_busy)
              const Padding(
                padding: EdgeInsets.symmetric(vertical: 8),
                child: Center(child: CircularProgressIndicator()),
              ),
            if (_error != null)
              Text(
                _error!,
                style: TextStyle(color: Theme.of(context).colorScheme.error),
              ),
            if (_status != null) Text(_status!),
            Wrap(
              spacing: 8,
              children: <Widget>[
                OutlinedButton(
                  key: const Key('stmm-rebuild-today'),
                  onPressed: _busy ? null : _rebuildToday,
                  child: const Text('Rebuild today'),
                ),
                OutlinedButton(
                  key: const Key('stmm-ensure-yesterday'),
                  onPressed: _busy ? null : _ensureYesterday,
                  child: const Text('Ensure yesterday'),
                ),
              ],
            ),
            _row('Retrieval available', _retrievalAvailable),
            ListTile(
              key: const Key('memory-auth-status'),
              title: const Text('Remote sync (accounts)'),
              subtitle: Text(
                _remoteSyncEnabled == true
                    ? 'Enabled by user'
                    : 'Disabled (local-only)',
              ),
            ),
            ListTile(
              key: const Key('memory-manifest-status'),
              title: const Text('Display-model manifest'),
              subtitle: Text(
                _manifestStatus ?? 'Not available from the daemon',
              ),
            ),
            if (mem is Map<String, dynamic>) ...<Widget>[
              _row('Summaries', mem['summaries']),
              _row('Journal entries', mem['journalEntries']),
              _row('Bytes', mem['bytes']),
            ],
            const ListTile(title: Text('Short-term summaries'), dense: true),
            if (_summaries.isEmpty)
              const ListTile(title: Text('No summaries'), dense: true)
            else
              for (final s in _summaries)
                ListTile(
                  title: Text((s['content'] as String?) ?? ''),
                  subtitle: Text('day ${s['day'] ?? ''}'),
                  dense: true,
                  trailing: IconButton(
                    key: const Key('memory-summary-delete'),
                    icon: const Icon(Icons.delete),
                    tooltip: 'Delete summary',
                    onPressed: () => _deleteSummary(s),
                  ),
                ),
            const SizedBox(height: 8),
            TextField(
              key: const Key('memory-summary-content'),
              controller: _summaryContentController,
              decoration: const InputDecoration(
                border: OutlineInputBorder(),
                labelText: 'New summary',
              ),
            ),
            const SizedBox(height: 8),
            TextField(
              key: const Key('memory-summary-day'),
              controller: _summaryDayController,
              decoration: const InputDecoration(
                border: OutlineInputBorder(),
                labelText: 'Summary day (YYYY-MM-DD)',
              ),
            ),
            const SizedBox(height: 8),
            FilledButton.icon(
              key: const Key('memory-summary-save'),
              onPressed: _busy ? null : _saveSummary,
              icon: const Icon(Icons.save),
              label: const Text('Save summary'),
            ),
              const ListTile(title: Text('Echo chips'), dense: true),
              if (_chips.isEmpty)
                const ListTile(title: Text('No echo chips'), dense: true)
              else
                for (final chip in _chips)
                  Builder(
                    builder: (context) {
                      final view = _chipView(chip.chipJson);
                      return ListTile(
                        key: Key('memory-chip-${chip.id}'),
                        title: Text(view.content),
                        subtitle: Text(view.type),
                        dense: true,
                        trailing: IconButton(
                          key: const Key('memory-chip-delete'),
                          icon: const Icon(Icons.delete),
                          tooltip: 'Delete echo chip',
                          onPressed: _busy ? null : () => _deleteChip(chip),
                        ),
                      );
                    },
                  ),
              const SizedBox(height: 8),
              TextField(
                key: const Key('memory-chip-text'),
                controller: _chipTextController,
                decoration: const InputDecoration(
                  border: OutlineInputBorder(),
                  labelText: 'New echo chip',
                ),
              ),
              const SizedBox(height: 8),
              DropdownButton<String>(
                key: const Key('memory-chip-type'),
                value: _chipType,
                items: const <DropdownMenuItem<String>>[
                  DropdownMenuItem(value: 'mood', child: Text('mood')),
                  DropdownMenuItem(value: 'flavor', child: Text('flavor')),
                  DropdownMenuItem(
                    value: 'journal_candidate',
                    child: Text('journal_candidate'),
                  ),
                ],
                onChanged: _busy
                    ? null
                    : (v) => setState(() => _chipType = v ?? 'mood'),
              ),
              const SizedBox(height: 8),
              FilledButton.icon(
                key: const Key('memory-chip-add'),
                onPressed: _busy ? null : _createChip,
                icon: const Icon(Icons.add),
                label: const Text('Add echo chip'),
              ),
            const ListTile(title: Text('Event log'), dense: true),
            if (_events.isEmpty)
              const ListTile(title: Text('No events'), dense: true)
            else
              for (final e in _events)
                ListTile(
                  title: Text((e['textSummary'] as String?) ?? ''),
                  subtitle: Text('${e['category'] ?? ''} · ${e['source'] ?? ''}'),
                  dense: true,
                ),
            FilledButton.icon(
              onPressed: _busy
                  ? null
                  : () async {
                      await widget.client.eventLogClear();
                      await _load();
                    },
              icon: const Icon(Icons.clear_all),
              label: const Text('Clear event log'),
            ),
            const SizedBox(height: 8),
            TextField(
              key: const Key('memory-search'),
              controller: _searchController,
              decoration: const InputDecoration(
                border: OutlineInputBorder(),
                labelText: 'Search journal',
              ),
              onChanged: _onSearchChanged,
              onSubmitted: (_) => _search(),
            ),
            const SizedBox(height: 8),
            FilledButton.icon(
              onPressed: _busy ? null : _search,
              icon: const Icon(Icons.search),
              label: const Text('Search'),
            ),
            const SizedBox(height: 8),
            TextField(
              key: const Key('memory-character-scope'),
              controller: _characterScopeController,
              onChanged: _scopeChanged,
              decoration: const InputDecoration(
                border: OutlineInputBorder(),
                labelText: 'Character id (scope)',
              ),
            ),
            const SizedBox(height: 8),
            TextField(
              key: const Key('memory-universe-scope'),
              controller: _universeScopeController,
              onChanged: _scopeChanged,
              decoration: const InputDecoration(
                border: OutlineInputBorder(),
                labelText: 'Universe id (scope)',
              ),
            ),
            const SizedBox(height: 8),
            TextField(
              key: const Key('memory-retrieval-search'),
              controller: _retrievalSearchController,
              decoration: const InputDecoration(
                border: OutlineInputBorder(),
                labelText: 'Search retrieved memories',
              ),
              onSubmitted: (_) => _retrievalSearch(),
            ),
            const SizedBox(height: 8),
            FilledButton.icon(
              key: const Key('memory-retrieval-search-button'),
              onPressed: _busy ? null : _retrievalSearch,
              icon: const Icon(Icons.search),
              label: const Text('Search retrieval'),
            ),
            const ListTile(title: Text('Retrieved memories'), dense: true),
            if (_retrievalResults.isEmpty)
              const ListTile(title: Text('No retrieved memories'), dense: true)
            else
              for (final r in _retrievalResults)
                ListTile(
                  title: Text((r['content'] as String?) ?? ''),
                  subtitle: Text((r['kind'] as String?) ?? ''),
                  dense: true,
                ),
            DropdownButton<String>(
              value: _kindFilter,
              items: const <DropdownMenuItem<String>>[
                DropdownMenuItem(value: 'all', child: Text('all')),
                DropdownMenuItem(value: 'note', child: Text('note')),
                DropdownMenuItem(value: 'milestone', child: Text('milestone')),
                DropdownMenuItem(value: 'dream', child: Text('dream')),
              ],
              onChanged: (v) => setState(() => _kindFilter = v ?? 'all'),
            ),
            const ListTile(title: Text('Journal entries'), dense: true),
            if (_entries.isEmpty)
              const ListTile(title: Text('No journal entries'), dense: true)
            else if (_visibleEntries.isEmpty)
              const ListTile(
                title: Text('No journal entries match.'),
                dense: true,
              )
            else
              for (final e in _visibleEntries)
                ListTile(
                  title: Text((e['content'] as String?) ?? ''),
                  subtitle: Text((e['kind'] as String?) ?? 'note'),
                  dense: true,
                  trailing: IconButton(
                    key: const Key('memory-entry-delete'),
                    icon: const Icon(Icons.delete),
                    tooltip: 'Delete journal entry',
                    onPressed: () => _deleteEntry(e),
                  ),
                ),
            const SizedBox(height: 8),
            TextField(
              controller: _appendController,
              decoration: const InputDecoration(
                border: OutlineInputBorder(),
                labelText: 'New journal entry',
              ),
            ),
            const SizedBox(height: 8),
            FilledButton.icon(
              onPressed: _busy ? null : _append,
              icon: const Icon(Icons.add),
              label: const Text('Append journal entry'),
            ),
          ],
        ),
        ),
      ),
    );
  }

  Widget _row(String label, Object? value) =>
      ListTile(title: Text(label), trailing: Text(value?.toString() ?? '—'));
}
