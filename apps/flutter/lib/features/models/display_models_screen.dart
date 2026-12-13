// SPDX-License-Identifier: GPL-3.0-or-later

import 'dart:async';

import 'package:flutter/material.dart';

import '../../connection/connection_error.dart';
import '../../daemon_client/daemon_client.dart';
import 'model_customizer_screen.dart';

/// Bundled client presets. The daemon catalog wins on id conflict (R-019);
/// these only fill gaps the daemon does not know about. Their binaries stay
/// client-side; only the selected id is persisted (see
/// `StageModelSettings.modelId` in `crates/anima-core/src/settings.rs`).
const List<DisplayModelDescriptor> _localPresets = <DisplayModelDescriptor>[
  DisplayModelDescriptor(
    id: 'preset-live2d-1',
    name: 'Live2D preset 1',
    format: 'live2d-directory',
    source: 'client preset',
    file: '',
    url: '',
  ),
  DisplayModelDescriptor(
    id: 'preset-live2d-2',
    name: 'Live2D preset 2',
    format: 'live2d-directory',
    source: 'client preset',
    file: '',
    url: '',
  ),
  DisplayModelDescriptor(
    id: 'preset-vrm-1',
    name: 'VRM preset 1',
    format: 'vrm',
    source: 'client preset',
    file: '',
    url: '',
  ),
  DisplayModelDescriptor(
    id: 'preset-vrm-2',
    name: 'VRM preset 2',
    format: 'vrm',
    source: 'client preset',
    file: '',
    url: '',
  ),
];

const List<String> _filterGroups = <String>[
  'all',
  'vrm',
  'live2d',
  'spine',
  'mmd',
];

/// Picker over the daemon display-model catalog (`display-model.list`) plus
/// the bundled client presets. Merge precedence is R-019: daemon ids win,
/// presets fill gaps. Selecting a model persists only its id into the
/// `stage-model` settings section; the rest of the section round-trips.
class DisplayModelsScreen extends StatefulWidget {
  const DisplayModelsScreen({super.key, required this.client});

  final DaemonClient client;

  @override
  State<DisplayModelsScreen> createState() => _DisplayModelsScreenState();
}

class _DisplayModelsScreenState extends State<DisplayModelsScreen> {
  static const String _section = 'stage-model';

  final TextEditingController _search = TextEditingController();

  List<DisplayModelDescriptor> _daemonModels = const <DisplayModelDescriptor>[];
  Set<String> _daemonIds = const <String>{};
  String? _selectedId;
  String _filter = 'all';
  String _query = '';
  int _generation = 0;
  bool _busy = false;
  bool _loaded = false;
  String? _error;
  String? _daemonNote;
  String? _status;

  @override
  void initState() {
    super.initState();
    unawaited(_load());
  }

  @override
  void dispose() {
    _search.dispose();
    super.dispose();
  }

  /// Daemon rows in daemon order, then presets whose ids the daemon did not
  /// claim (R-019 merge precedence).
  List<DisplayModelDescriptor> get _merged => <DisplayModelDescriptor>[
    ..._daemonModels,
    for (final preset in _localPresets)
      if (!_daemonIds.contains(preset.id)) preset,
  ];

  List<DisplayModelDescriptor> get _visible {
    final query = _query.trim().toLowerCase();
    return _merged
        .where((model) {
          if (_filter != 'all' && _formatGroup(model.format) != _filter) {
            return false;
          }
          if (query.isEmpty) return true;
          return model.name.toLowerCase().contains(query) ||
              model.id.toLowerCase().contains(query);
        })
        .toList(growable: false);
  }

  Future<void> _load() async {
    final generation = ++_generation;
    setState(() {
      _busy = true;
      _error = null;
      _status = null;
    });
    String? selectedId;
    String? settingsError;
    try {
      final settings = await widget.client.settingsGet(_section);
      final rawId = settings['modelId'];
      if (rawId is String && rawId.isNotEmpty) selectedId = rawId;
    } on Object catch (e) {
      settingsError = userSafeConnectionError(
        e,
        context: 'display-model.settings.load',
      );
    }
    // A failed catalog read must not hide the client presets.
    List<DisplayModelDescriptor> daemonModels =
        const <DisplayModelDescriptor>[];
    String? daemonNote;
    try {
      daemonModels = await widget.client.displayModelList();
    } on Object catch (e) {
      daemonNote = userSafeConnectionError(e, context: 'display-model.list');
    }
    if (!mounted || generation != _generation) return;
    setState(() {
      _selectedId = selectedId;
      _daemonModels = daemonModels;
      _daemonIds = daemonModels.map((model) => model.id).toSet();
      _error = settingsError;
      _daemonNote = daemonNote;
      _loaded = true;
    });
    _finishBusy(generation);
  }

  void _finishBusy(int generation) {
    if (mounted && generation == _generation) {
      setState(() => _busy = false);
    }
  }

  Future<void> _select(DisplayModelDescriptor model) async {
    if (_busy) return;
    setState(() {
      _busy = true;
      _error = null;
      _status = null;
    });
    try {
      // Re-read before writing so unknown keys in the section survive.
      final fresh = await widget.client.settingsGet(_section);
      final updated = Map<String, dynamic>.from(fresh)..['modelId'] = model.id;
      final ok = await widget.client.settingsSet(_section, updated);
      if (!mounted) return;
      setState(() {
        if (ok) {
          _selectedId = model.id;
          _status = 'Selected ${model.name}.';
        } else {
          _error = 'The display model was not saved.';
        }
      });
    } on Object catch (e) {
      if (mounted) {
        setState(
          () => _error = userSafeConnectionError(
            e,
            context: 'display-model.select',
          ),
        );
      }
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  static String _formatGroup(String format) {
    final wire = format.toLowerCase();
    if (wire.startsWith('vrm')) return 'vrm';
    if (wire.contains('live2d')) return 'live2d';
    if (wire.contains('spine')) return 'spine';
    if (wire.contains('pmx') || wire.contains('pmd')) return 'mmd';
    return wire;
  }

  static String _formatLabel(String format) => switch (_formatGroup(format)) {
    'vrm' => 'VRM',
    'live2d' => 'Live2D',
    'spine' => 'Spine',
    'mmd' => 'MMD',
    _ => format,
  };

  static IconData _formatIcon(String format) => switch (_formatGroup(format)) {
    'vrm' => Icons.view_in_ar_outlined,
    'live2d' => Icons.face_outlined,
    'spine' => Icons.animation_outlined,
    'mmd' => Icons.music_note_outlined,
    _ => Icons.category_outlined,
  };

  @override
  Widget build(BuildContext context) {
    final visible = _visible;
    return Scaffold(
      appBar: AppBar(
        title: const Text('Display Models'),
        actions: <Widget>[
          IconButton(
            key: const Key('display-models-refresh'),
            icon: const Icon(Icons.refresh),
            tooltip: 'Refresh',
            onPressed: _busy ? null : _load,
          ),
        ],
      ),
      body: !_loaded && _busy
          ? const Center(child: CircularProgressIndicator())
          : ListView(
              padding: const EdgeInsets.all(16),
              children: <Widget>[
                const Text(
                  'Pick the companion avatar shown on stage. Daemon catalog '
                  'entries win over bundled presets with the same id.',
                ),
                const SizedBox(height: 12),
                TextField(
                  key: const Key('display-model-search'),
                  controller: _search,
                  decoration: const InputDecoration(
                    labelText: 'Search models',
                    prefixIcon: Icon(Icons.search),
                  ),
                  onChanged: (value) => setState(() => _query = value),
                ),
                const SizedBox(height: 8),
                Wrap(
                  spacing: 8,
                  children: <Widget>[
                    for (final group in _filterGroups)
                      ChoiceChip(
                        key: ValueKey<String>('display-filter-$group'),
                        label: Text(
                          group == 'all' ? 'All' : _formatLabel(group),
                        ),
                        selected: _filter == group,
                        onSelected: (_) => setState(() => _filter = group),
                      ),
                  ],
                ),
                if (_daemonNote != null) ...<Widget>[
                  const SizedBox(height: 8),
                  Text(
                    'Daemon catalog unavailable: $_daemonNote '
                    'Showing bundled presets only.',
                    key: const Key('display-daemon-note'),
                  ),
                ],
                if (_error != null)
                  Padding(
                    padding: const EdgeInsets.only(top: 8),
                    child: Text(
                      _error!,
                      key: const Key('display-model-error'),
                      style: TextStyle(
                        color: Theme.of(context).colorScheme.error,
                      ),
                    ),
                  ),
                if (_status != null)
                  Padding(
                    padding: const EdgeInsets.only(top: 8),
                    child: Text(
                      _status!,
                      key: const Key('display-model-status'),
                    ),
                  ),
                const SizedBox(height: 8),
                if (visible.isEmpty)
                  const ListTile(title: Text('No display models match.'))
                else
                  for (final model in visible)
                    ListTile(
                      key: ValueKey<String>('display-model-${model.id}'),
                      leading: Icon(_formatIcon(model.format)),
                      title: Text(model.name),
                      subtitle: Text(
                        '${_formatLabel(model.format)} · '
                        '${_daemonIds.contains(model.id) ? model.source : 'Client preset'}',
                      ),
                      selected: model.id == _selectedId,
                      trailing: Row(
                        mainAxisSize: MainAxisSize.min,
                        children: <Widget>[
                          if (model.id == _selectedId) const Icon(Icons.check),
                          IconButton(
                            key: ValueKey<String>(
                              'display-model-customize-${model.id}',
                            ),
                            icon: const Icon(Icons.tune_outlined),
                            tooltip: 'Customize model',
                            onPressed: () => Navigator.of(context).push(
                              MaterialPageRoute<void>(
                                builder: (_) => ModelCustomizerScreen(
                                  client: widget.client,
                                  modelId: model.id,
                                ),
                              ),
                            ),
                          ),
                        ],
                      ),
                      onTap: _busy ? null : () => _select(model),
                    ),
              ],
            ),
    );
  }
}
