// SPDX-License-Identifier: GPL-3.0-or-later

// Flutter parity for the deleted Vue ModelCustomizer
// (`packages/stage-ui/src/components/scenarios/settings/model-settings/
// ModelCustomizer.vue`, web-death C3 `f40c2d277`): per-display-model
// expression/motion capability
// labels and usable flags, outfit slots, and VFX keyword bindings.
//
// Capability enumeration is daemon-first, mirroring the TS store resolver
// (`getOrLoadModelCapabilities` in display-models.ts): `CatalogDescriptor`
// rows already carry `expressionCapabilities` / `motionCapabilities` /
// `outfits` / `vfxMappings` verbatim over `display-model.resolve`, and the
// daemon resolves from the same `stage-model` settings catalog this screen
// reads, so one `settings.get('stage-model')` supplies both the rows and
// the round-trip base. The TS fallback that scans a local model binary
// (Live2D zip / VRM glTF) has no Flutter leg: this client keeps no local
// model binaries, and the native `ModelBackend` exposes no introspection
// channel, so a catalog row without capabilities simply renders empty.
//
// Edits write the whole `stage-model` section back with `settings.set`
// (the avatar editor precedent): only the target catalog row's capability,
// outfit, and VFX fields change; `modelId`, sibling rows, and unknown keys
// at every level round-trip untouched. A present field of the wrong JSON
// type fails closed: the screen shows an error and writes nothing. Each
// edit persists immediately (TS `saveMetadata` parity) and reverts on
// failure. Click-to-preview triggers, the Live2D DSL advanced tabs
// (switches/choices/reactions/parts/intimacy), and sandbox token insertion
// have no Flutter/daemon data leg and are intentionally absent.

import 'dart:async';

import 'package:flutter/material.dart';

import '../../connection/connection_error.dart';
import '../../daemon_client/daemon_client.dart';

const String _kSection = 'stage-model';

/// Default VFX keyword bindings, mirrored from the deleted TS
/// AuraController (`DEFAULT_VFX_MAPPINGS` in
/// `packages/stage-ui-three/src/vfx/auras/`, web-death C3 `f40c2d277`).
const Map<String, List<String>> _kDefaultVfxMappings = <String, List<String>>{
  'fire': <String>['angry', 'anger', 'rage', 'furious', 'fire', 'burn'],
  'electric': <String>[
    'excited',
    'focused',
    'spark',
    'electric',
    'shocked',
    'energetic',
  ],
  'magic': <String>[
    'magic',
    'mystic',
    'arcane',
    'wonder',
    'spell',
    'curious',
    'think',
  ],
  'verdant': <String>[
    'peaceful',
    'calm',
    'verdant',
    'nature',
    'healed',
    'relax',
  ],
};

const List<String> _kVfxKeys = <String>[
  'fire',
  'electric',
  'magic',
  'verdant',
];

const Map<String, String> _kVfxLabels = <String, String>{
  'fire': 'Fire Boost',
  'electric': 'Electric Boost',
  'magic': 'Magic Boost',
  'verdant': 'Verdant Boost',
};

/// Default outfit icon written into new slots (TS `slotIcon` default).
const String _kDefaultOutfitIcon = 'i-solar:t-shirt-bold-duotone';

/// TS wardrobe cap (`ModelCustomizer.saveOutfitSlot`).
const int _kMaxOutfitSlots = 8;

class ModelCustomizerScreen extends StatefulWidget {
  const ModelCustomizerScreen({
    super.key,
    required this.client,
    required this.modelId,
  });

  final DaemonClient client;
  final String modelId;

  @override
  State<ModelCustomizerScreen> createState() => _ModelCustomizerScreenState();
}

class _ModelCustomizerScreenState extends State<ModelCustomizerScreen> {
  Map<String, dynamic> _section = const <String, dynamic>{};
  List<dynamic> _catalog = <dynamic>[];
  int _rowIndex = -1;
  String _format = '';

  bool _loaded = false;
  bool _busy = false;
  String? _error;
  String? _status;
  String? _shapeError;
  int _generation = 0;

  String _tab = 'expressions';
  bool _usableOnly = true;
  bool _renamedOnly = false;

  String? _editingField;
  String? _editingKey;
  final TextEditingController _renameController = TextEditingController();

  final TextEditingController _outfitName = TextEditingController();
  final TextEditingController _outfitTag = TextEditingController();
  final TextEditingController _outfitMeshes = TextEditingController();
  final Map<String, TextEditingController> _vfxInputs =
      <String, TextEditingController>{
        for (final key in _kVfxKeys) key: TextEditingController(),
      };

  @override
  void initState() {
    super.initState();
    unawaited(_load());
  }

  @override
  void dispose() {
    _renameController.dispose();
    _outfitName.dispose();
    _outfitTag.dispose();
    _outfitMeshes.dispose();
    for (final controller in _vfxInputs.values) {
      controller.dispose();
    }
    super.dispose();
  }

  // -------------------------------------------------------------------------
  // Load / parse
  // -------------------------------------------------------------------------

  Future<void> _load() async {
    final generation = ++_generation;
    setState(() {
      _busy = true;
      _error = null;
      _status = null;
    });
    try {
      final section = await widget.client.settingsGet(_kSection);
      if (!mounted || generation != _generation) return;
      setState(() {
        _section = section;
        _parse(section);
        _loaded = true;
      });
    } on Object catch (e) {
      if (!mounted || generation != _generation) return;
      setState(() {
        _loaded = false;
        _error = userSafeConnectionError(
          e,
          context: 'model-customizer.load',
        );
      });
    } finally {
      if (mounted && generation == _generation) {
        setState(() => _busy = false);
      }
    }
  }

  /// Split the loaded section into the working catalog copy. Anything
  /// shape-breaking in the target row fails closed via [_shapeError];
  /// unrelated rows and keys are never inspected beyond the catalog shape.
  void _parse(Map<String, dynamic> section) {
    _rowIndex = -1;
    _shapeError = null;
    _format = '';
    final rawCatalog = section['catalog'];
    if (rawCatalog == null) {
      _catalog = <dynamic>[];
      return;
    }
    if (rawCatalog is! List) {
      _catalog = <dynamic>[];
      _shapeError = 'The stored model catalog is malformed. Nothing was changed.';
      return;
    }
    _catalog = _deepCopyList(rawCatalog);
    for (var i = 0; i < _catalog.length; i++) {
      final row = _catalog[i];
      if (row is Map<String, dynamic> && row['id'] == widget.modelId) {
        _rowIndex = i;
        break;
      }
    }
    if (_rowIndex < 0) return;
    final row = _catalog[_rowIndex] as Map<String, dynamic>;
    final format = row['format'];
    _format = format is String ? format : '';
    if (!_validCapabilityRows(row['expressionCapabilities']) ||
        !_validCapabilityRows(row['motionCapabilities']) ||
        !_validOutfits(row['outfits']) ||
        !_validVfx(row['vfxMappings'])) {
      _shapeError =
          'This model\'s stored mappings are malformed. '
          'Nothing was changed.';
      return;
    }
    // TS initializes local VFX state to the defaults and replaces it
    // wholesale when the model carries its own map; mirror both legs.
    if (!row.containsKey('vfxMappings') || row['vfxMappings'] == null) {
      row['vfxMappings'] = <String, dynamic>{
        for (final entry in _kDefaultVfxMappings.entries)
          entry.key: List<String>.from(entry.value),
      };
    }
  }

  static bool _validCapabilityRows(Object? value) {
    if (value == null) return true;
    if (value is! List) return false;
    for (final row in value) {
      if (row is! Map) return false;
      if (row['rawKey'] is! String) return false;
      if (row.containsKey('label') && row['label'] is! String) return false;
      if (row.containsKey('usable') && row['usable'] is! bool) return false;
    }
    return true;
  }

  static bool _validOutfits(Object? value) {
    if (value == null) return true;
    if (value is! List) return false;
    for (final row in value) {
      if (row is! Map) return false;
      if (row.containsKey('id') && row['id'] is! String) return false;
      if (row.containsKey('name') && row['name'] is! String) return false;
      if (row.containsKey('tag') && row['tag'] is! String) return false;
      if (row.containsKey('icon') && row['icon'] is! String) return false;
      if (row.containsKey('defaultEnabled') &&
          row['defaultEnabled'] is! bool) {
        return false;
      }
      final meshes = row['meshes'];
      if (meshes != null &&
          (meshes is! List || meshes.any((mesh) => mesh is! String))) {
        return false;
      }
    }
    return true;
  }

  static bool _validVfx(Object? value) {
    if (value == null) return true;
    if (value is! Map) return false;
    for (final keywords in value.values) {
      if (keywords is! List || keywords.any((keyword) => keyword is! String)) {
        return false;
      }
    }
    return true;
  }

  // -------------------------------------------------------------------------
  // Derived row access
  // -------------------------------------------------------------------------

  Map<String, dynamic>? get _row =>
      _rowIndex >= 0 && _rowIndex < _catalog.length
      ? _catalog[_rowIndex] as Map<String, dynamic>
      : null;

  static String _formatGroup(String format) {
    final wire = format.toLowerCase();
    if (wire.startsWith('vrm')) return 'vrm';
    if (wire.contains('live2d')) return 'live2d';
    if (wire.contains('spine')) return 'spine';
    if (wire.contains('pmx') || wire.contains('pmd')) return 'mmd';
    return wire;
  }

  bool get _knownFormat =>
      const <String>{'vrm', 'live2d', 'spine', 'mmd'}.contains(
        _formatGroup(_format),
      );

  List<Map<String, dynamic>> _capabilityRows(String field) {
    final rows = _row?[field];
    if (rows is! List) return const <Map<String, dynamic>>[];
    return <Map<String, dynamic>>[
      for (final row in rows)
        if (row is Map<String, dynamic>) row,
    ];
  }

  List<Map<String, dynamic>> _outfitRows() {
    final rows = _row?['outfits'];
    if (rows is! List) return const <Map<String, dynamic>>[];
    return <Map<String, dynamic>>[
      for (final row in rows)
        if (row is Map<String, dynamic>) row,
    ];
  }

  List<String> _vfxKeywords(String key) {
    final mappings = _row?['vfxMappings'];
    if (mappings is! Map) return const <String>[];
    final keywords = mappings[key];
    if (keywords is! List) return const <String>[];
    return <String>[for (final keyword in keywords) keyword as String];
  }

  static String _capKey(Map<String, dynamic> row) => row['rawKey'] as String;

  static String _capLabel(Map<String, dynamic> row) {
    final label = row['label'];
    return label is String && label.isNotEmpty ? label : _capKey(row);
  }

  static bool _capUsable(Map<String, dynamic> row) =>
      row['usable'] is bool ? row['usable'] as bool : true;

  List<String> get _tabs {
    final group = _formatGroup(_format);
    return <String>[
      'expressions',
      if (_capabilityRows('motionCapabilities').isNotEmpty) 'motions',
      if (group == 'vrm') 'outfits',
      if (group == 'vrm' || group == 'mmd') 'vfx',
    ];
  }

  String get _effectiveTab =>
      _tabs.contains(_tab) ? _tab : 'expressions';

  // -------------------------------------------------------------------------
  // Persist: mutate the working catalog, write the whole section, revert
  // on failure. TS `saveMetadata` parity (immediate persist per edit).
  // -------------------------------------------------------------------------

  Future<bool> _mutate(void Function() change) async {
    if (_busy || _shapeError != null || _row == null) return false;
    final snapshot = _deepCopyList(_catalog);
    setState(() {
      _busy = true;
      _error = null;
      _status = null;
      change();
    });
    try {
      final updated = Map<String, dynamic>.from(_section)
        ..['catalog'] = _catalog;
      final ok = await widget.client.settingsSet(_kSection, updated);
      if (!mounted) return false;
      setState(() {
        _busy = false;
        if (ok) {
          _section = updated;
          _status = 'Model mappings saved.';
        } else {
          _catalog = snapshot;
          _error = 'Model mappings were not saved.';
        }
      });
      return ok;
    } on Object catch (e) {
      if (!mounted) return false;
      setState(() {
        _busy = false;
        _catalog = snapshot;
        _error = userSafeConnectionError(e, context: 'model-customizer.save');
      });
      return false;
    }
  }

  Future<void> _toggleUsable(String field, Map<String, dynamic> row) async {
    final next = !_capUsable(row);
    await _mutate(() => row['usable'] = next);
  }

  void _startEditing(String field, Map<String, dynamic> row) {
    setState(() {
      _editingField = field;
      _editingKey = _capKey(row);
      _renameController.text = _capLabel(row);
    });
  }

  Future<void> _commitRename() async {
    final field = _editingField;
    final key = _editingKey;
    if (field == null || key == null) return;
    final label = _renameController.text.trim();
    Map<String, dynamic>? target;
    for (final row in _capabilityRows(field)) {
      if (_capKey(row) == key) target = row;
    }
    setState(() {
      _editingField = null;
      _editingKey = null;
    });
    if (target == null) return;
    final row = target;
    await _mutate(() => row['label'] = label.isEmpty ? key : label);
  }

  void _cancelRename() {
    setState(() {
      _editingField = null;
      _editingKey = null;
    });
  }

  Future<void> _addOutfit() async {
    final name = _outfitName.text.trim();
    final meshes = <String>[
      for (final part in _outfitMeshes.text.split(','))
        if (part.trim().isNotEmpty) part.trim(),
    ];
    if (name.isEmpty || meshes.isEmpty || _busy) return;
    if (_outfitRows().length >= _kMaxOutfitSlots) {
      setState(() => _error = 'Maximum 8 outfit slots reached.');
      return;
    }
    final row = _row!;
    final ok = await _mutate(() {
      var outfits = row['outfits'];
      if (outfits is! List) {
        outfits = <dynamic>[];
        row['outfits'] = outfits;
      }
      outfits.add(<String, dynamic>{
        'id': 'outfit-${DateTime.now().microsecondsSinceEpoch}',
        'name': name,
        'tag': _outfitTag.text.trim(),
        'icon': _kDefaultOutfitIcon,
        'meshes': meshes,
        'defaultEnabled': true,
      });
    });
    if (ok) {
      _outfitName.clear();
      _outfitTag.clear();
      _outfitMeshes.clear();
    }
  }

  Future<void> _deleteOutfit(int index) async {
    final row = _row!;
    await _mutate(() {
      final outfits = row['outfits'];
      if (outfits is List && index >= 0 && index < outfits.length) {
        outfits.removeAt(index);
      }
    });
  }

  Map<String, dynamic> _ensureVfxMap() {
    final row = _row!;
    var mappings = row['vfxMappings'];
    if (mappings is! Map<String, dynamic>) {
      mappings = _deepCopyMap(mappings as Map? ?? const <String, dynamic>{});
      row['vfxMappings'] = mappings;
    }
    return mappings;
  }

  Future<void> _addVfxKeyword(String key) async {
    final input = _vfxInputs[key]!.text.trim().toLowerCase();
    if (input.isEmpty || _busy) return;
    if (_vfxKeywords(key).contains(input)) return;
    final ok = await _mutate(() {
      final mappings = _ensureVfxMap();
      var keywords = mappings[key];
      if (keywords is! List) {
        keywords = <dynamic>[];
        mappings[key] = keywords;
      }
      keywords.add(input);
    });
    if (ok) _vfxInputs[key]!.clear();
  }

  Future<void> _removeVfxKeyword(String key, String keyword) async {
    await _mutate(() {
      final mappings = _row!['vfxMappings'];
      if (mappings is Map<String, dynamic>) {
        final keywords = mappings[key];
        if (keywords is List) keywords.remove(keyword);
      }
    });
  }

  Future<void> _resetVfx(String key) async {
    await _mutate(() {
      _ensureVfxMap()[key] = List<String>.from(_kDefaultVfxMappings[key]!);
    });
  }

  // -------------------------------------------------------------------------
  // Build
  // -------------------------------------------------------------------------

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(
        title: const Text('Model Customizer'),
        actions: <Widget>[
          IconButton(
            key: const Key('model-customizer-refresh'),
            icon: const Icon(Icons.refresh),
            tooltip: 'Refresh',
            onPressed: _busy ? null : _load,
          ),
        ],
      ),
      body: _buildBody(context),
    );
  }

  Widget _buildBody(BuildContext context) {
    if (!_loaded && _busy) {
      return const Center(child: CircularProgressIndicator());
    }
    if (!_loaded) {
      return Center(
        child: Padding(
          padding: const EdgeInsets.all(16),
          child: Text(
            _error ?? 'Model mappings could not be loaded.',
            key: const Key('model-customizer-load-error'),
            style: TextStyle(color: Theme.of(context).colorScheme.error),
          ),
        ),
      );
    }
    if (_shapeError != null) {
      return Center(
        child: Padding(
          padding: const EdgeInsets.all(16),
          child: Text(
            _shapeError!,
            key: const Key('model-customizer-shape-error'),
            style: TextStyle(color: Theme.of(context).colorScheme.error),
          ),
        ),
      );
    }
    if (_row == null || !_knownFormat) {
      return const Center(
        child: Padding(
          padding: EdgeInsets.all(16),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: <Widget>[
              Icon(Icons.inventory_2_outlined, size: 40),
              SizedBox(height: 8),
              Text(
                'No Creative Controls Available',
                key: Key('model-customizer-empty'),
                style: TextStyle(fontWeight: FontWeight.w600),
              ),
              SizedBox(height: 4),
              Text(
                'This character model does not contain any expressions or '
                'motions. Select a model that supports metadata.',
                textAlign: TextAlign.center,
              ),
            ],
          ),
        ),
      );
    }
    final tab = _effectiveTab;
    return SingleChildScrollView(
      padding: const EdgeInsets.all(16),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: <Widget>[
          SegmentedButton<String>(
            key: const Key('model-customizer-tabs'),
            showSelectedIcon: false,
            segments: <ButtonSegment<String>>[
              for (final id in _tabs)
                ButtonSegment<String>(value: id, label: Text(_tabLabel(id))),
            ],
            selected: <String>{tab},
            onSelectionChanged: _busy
                ? null
                : (selection) => setState(() => _tab = selection.first),
          ),
          if (_error != null)
            Padding(
              padding: const EdgeInsets.only(top: 12),
              child: Text(
                _error!,
                key: const Key('model-customizer-error'),
                style: TextStyle(
                  color: Theme.of(context).colorScheme.error,
                ),
              ),
            ),
          if (_status != null)
            Padding(
              padding: const EdgeInsets.only(top: 12),
              child: Text(
                _status!,
                key: const Key('model-customizer-status'),
              ),
            ),
          if (tab == 'expressions' || tab == 'motions') ...<Widget>[
            const SizedBox(height: 12),
            _buildFilters(tab),
            const SizedBox(height: 8),
            _buildCapabilityList(tab),
          ] else if (tab == 'outfits') ...<Widget>[
            const SizedBox(height: 12),
            _buildOutfits(),
          ] else if (tab == 'vfx') ...<Widget>[
            const SizedBox(height: 12),
            _buildVfx(),
          ],
        ],
      ),
    );
  }

  String _tabLabel(String id) => switch (id) {
    'expressions' => _capabilityTabLabel(
      'Emotions',
      _capabilityRows('expressionCapabilities'),
    ),
    'motions' => _capabilityTabLabel(
      'Motions',
      _capabilityRows('motionCapabilities'),
    ),
    'outfits' => 'Outfits (${_outfitRows().length})',
    _ => 'VFX & Auras (4)',
  };

  static String _capabilityTabLabel(
    String name,
    List<Map<String, dynamic>> rows,
  ) {
    final usable = rows.where(_capUsable).length;
    return '$name ($usable/${rows.length})';
  }

  Widget _buildFilters(String tab) {
    final rows = _capabilityRows(
      tab == 'expressions' ? 'expressionCapabilities' : 'motionCapabilities',
    );
    final usableCount = rows.where(_capUsable).length;
    return Wrap(
      spacing: 8,
      children: <Widget>[
        ChoiceChip(
          key: const Key('cap-filter-usable'),
          label: Text('Usable ($usableCount)'),
          selected: _usableOnly,
          onSelected: _busy
              ? null
              : (value) => setState(() => _usableOnly = value),
        ),
        ChoiceChip(
          key: const Key('cap-filter-all'),
          label: Text('All (${rows.length})'),
          selected: !_usableOnly,
          onSelected: _busy
              ? null
              : (value) => setState(() => _usableOnly = !value),
        ),
        FilterChip(
          key: const Key('cap-filter-renamed'),
          label: const Text('Renamed only'),
          selected: _renamedOnly,
          onSelected: _busy
              ? null
              : (value) => setState(() => _renamedOnly = value),
        ),
      ],
    );
  }

  List<Map<String, dynamic>> _visibleCapabilities(String field) {
    var rows = _capabilityRows(field);
    if (_usableOnly) rows = rows.where(_capUsable).toList(growable: false);
    if (_renamedOnly) {
      rows = rows
          .where((row) => _capLabel(row) != _capKey(row))
          .toList(growable: false);
    }
    return rows;
  }

  Widget _buildCapabilityList(String tab) {
    final field = tab == 'expressions'
        ? 'expressionCapabilities'
        : 'motionCapabilities';
    final rows = _visibleCapabilities(field);
    if (rows.isEmpty) {
      return Text(
        tab == 'expressions'
            ? 'No expressions match filters'
            : 'No motions match filters',
        key: Key('cap-empty-$tab'),
        textAlign: TextAlign.center,
      );
    }
    return Column(
      children: <Widget>[
        for (final row in rows) _buildCapabilityRow(field, row),
      ],
    );
  }

  Widget _buildCapabilityRow(String field, Map<String, dynamic> row) {
    final key = _capKey(row);
    final editing = _editingField == field && _editingKey == key;
    return ListTile(
      key: ValueKey<String>('cap-$field-$key'),
      contentPadding: EdgeInsets.zero,
      title: editing
          ? TextField(
              key: const Key('cap-edit-field'),
              controller: _renameController,
              autofocus: true,
              decoration: const InputDecoration(
                labelText: 'Label',
                isDense: true,
              ),
              onSubmitted: (_) => _commitRename(),
            )
          : Text(_capLabel(row)),
      subtitle: Text(key),
      trailing: Row(
        mainAxisSize: MainAxisSize.min,
        children: <Widget>[
          if (editing) ...<Widget>[
            IconButton(
              key: const Key('cap-edit-commit'),
              icon: const Icon(Icons.check),
              tooltip: 'Save label',
              onPressed: _busy ? null : _commitRename,
            ),
            IconButton(
              key: const Key('cap-edit-cancel'),
              icon: const Icon(Icons.close),
              tooltip: 'Cancel',
              onPressed: _busy ? null : _cancelRename,
            ),
          ] else ...<Widget>[
            IconButton(
              key: ValueKey<String>('cap-rename-$field-$key'),
              icon: const Icon(Icons.edit_outlined),
              tooltip: 'Rename',
              onPressed: _busy ? null : () => _startEditing(field, row),
            ),
            IconButton(
              key: ValueKey<String>('cap-usable-$field-$key'),
              icon: Icon(
                _capUsable(row)
                    ? Icons.check_circle
                    : Icons.cancel_outlined,
              ),
              tooltip: _capUsable(row)
                  ? 'Usable (tap to disable)'
                  : 'Disabled (tap to enable)',
              onPressed: _busy ? null : () => _toggleUsable(field, row),
            ),
          ],
        ],
      ),
    );
  }

  Widget _buildOutfits() {
    final outfits = _outfitRows();
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: <Widget>[
        if (outfits.isEmpty)
          const Text(
            'No outfit slots yet.',
            key: Key('outfits-empty'),
            textAlign: TextAlign.center,
          )
        else
          for (var i = 0; i < outfits.length; i++)
            ListTile(
              key: ValueKey<String>('outfit-row-$i'),
              contentPadding: EdgeInsets.zero,
              leading: const Icon(Icons.checkroom_outlined),
              title: Text(
                outfits[i]['name'] is String
                    ? outfits[i]['name'] as String
                    : 'Untitled outfit',
              ),
              subtitle: Text(
                <String>[
                  if (outfits[i]['tag'] is String &&
                      (outfits[i]['tag'] as String).isNotEmpty)
                    outfits[i]['tag'] as String,
                  if (outfits[i]['meshes'] is List)
                    '${(outfits[i]['meshes'] as List).length} meshes',
                ].join(' · '),
              ),
              trailing: IconButton(
                key: ValueKey<String>('outfit-delete-$i'),
                icon: const Icon(Icons.delete_outline),
                tooltip: 'Remove outfit slot',
                onPressed: _busy ? null : () => _deleteOutfit(i),
              ),
            ),
        const SizedBox(height: 16),
        TextField(
          key: const Key('outfit-name-field'),
          controller: _outfitName,
          enabled: !_busy,
          decoration: const InputDecoration(
            labelText: 'Outfit name',
            isDense: true,
          ),
        ),
        const SizedBox(height: 8),
        TextField(
          key: const Key('outfit-tag-field'),
          controller: _outfitTag,
          enabled: !_busy,
          decoration: const InputDecoration(
            labelText: 'Tag (optional)',
            isDense: true,
          ),
        ),
        const SizedBox(height: 8),
        TextField(
          key: const Key('outfit-meshes-field'),
          controller: _outfitMeshes,
          enabled: !_busy,
          decoration: const InputDecoration(
            labelText: 'Meshes (comma-separated names)',
            isDense: true,
          ),
        ),
        const SizedBox(height: 8),
        FilledButton(
          key: const Key('outfit-add-button'),
          onPressed: _busy ? null : _addOutfit,
          child: const Text('Save outfit'),
        ),
      ],
    );
  }

  Widget _buildVfx() {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: <Widget>[
        for (final key in _kVfxKeys) ...<Widget>[
          Row(
            children: <Widget>[
              Expanded(
                child: Text(
                  _kVfxLabels[key]!,
                  style: const TextStyle(fontWeight: FontWeight.w600),
                ),
              ),
              TextButton(
                key: ValueKey<String>('vfx-reset-$key'),
                onPressed: _busy ? null : () => _resetVfx(key),
                child: const Text('Reset'),
              ),
            ],
          ),
          Wrap(
            spacing: 8,
            children: <Widget>[
              for (final keyword in _vfxKeywords(key))
                InputChip(
                  key: ValueKey<String>('vfx-chip-$key-$keyword'),
                  label: Text(keyword),
                  deleteIcon: const Icon(Icons.close, size: 16),
                  onDeleted: _busy
                      ? null
                      : () => _removeVfxKeyword(key, keyword),
                ),
            ],
          ),
          const SizedBox(height: 8),
          Row(
            children: <Widget>[
              Expanded(
                child: TextField(
                  key: ValueKey<String>('vfx-input-$key'),
                  controller: _vfxInputs[key],
                  enabled: !_busy,
                  decoration: const InputDecoration(
                    labelText: 'Keyword',
                    isDense: true,
                  ),
                  onSubmitted: (_) => _addVfxKeyword(key),
                ),
              ),
              const SizedBox(width: 8),
              FilledButton(
                key: ValueKey<String>('vfx-add-$key'),
                onPressed: _busy ? null : () => _addVfxKeyword(key),
                child: const Text('Bind'),
              ),
            ],
          ),
          const SizedBox(height: 16),
        ],
      ],
    );
  }

  // -------------------------------------------------------------------------
  // Deep-copy helpers (loaded JSON is untyped; copy structure, keep values)
  // -------------------------------------------------------------------------

  static Object? _deepCopy(Object? value) => switch (value) {
    Map<dynamic, dynamic> map => _deepCopyMap(map),
    List<dynamic> list => _deepCopyList(list),
    _ => value,
  };

  static Map<String, dynamic> _deepCopyMap(Map<dynamic, dynamic> map) =>
      <String, dynamic>{
        for (final entry in map.entries) '${entry.key}': _deepCopy(entry.value),
      };

  static List<dynamic> _deepCopyList(List<dynamic> list) =>
      <dynamic>[for (final value in list) _deepCopy(value)];
}
