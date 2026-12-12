// SPDX-License-Identifier: GPL-3.0-or-later

// Editor for the six daemon-backed companion-avatar settings sections that
// previously had no Flutter surface (blocking deletion of the Vue stage-model,
// live2d, spine, mmd, positioning and stage-window stores). Each section is
// read with `settings.get` and written whole with `settings.set`, so unknown
// keys the daemon carries round-trip untouched. A present field of the wrong
// JSON type fails closed (nothing is written); a finite numeric is clamped
// into range.

import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../../connection/connection_error.dart';
import '../../daemon_client/daemon_client.dart';

/// Sections edited here, in display order. Each string is a `SettingsSection`
/// key registered in `settings_section()` in `crates/anima-daemon/src/core.rs`.
const List<String> _kSectionKeys = <String>[
  'stage-model',
  'live2d',
  'spine',
  'mmd',
  'positioning',
  'stage-window',
];

/// Bundled MAGIC profile ids, mirrored from the TS profile registry
/// (`idle-calm` / `speaking-excited`); the daemon default is
/// `speaking-excited`.
const List<String> _live2dMagicProfileIds = <String>[
  'speaking-excited',
  'idle-calm',
];

class AvatarModelSettingsEditor extends StatefulWidget {
  const AvatarModelSettingsEditor({super.key, required this.client});

  final DaemonClient client;

  @override
  State<AvatarModelSettingsEditor> createState() =>
      _AvatarModelSettingsEditorState();
}

/// One loaded section: the daemon's own map plus the user's edits. [values]
/// starts as the loaded map so a save round-trips every key this editor does
/// not surface.
class _Draft {
  _Draft(this.values) : loaded = true;

  _Draft.unavailable() : values = const <String, dynamic>{}, loaded = false;

  Map<String, dynamic> values;
  bool loaded;
}

class _AvatarModelSettingsEditorState extends State<AvatarModelSettingsEditor> {
  final Map<String, _Draft> _drafts = <String, _Draft>{
    for (final key in _kSectionKeys) key: _Draft.unavailable(),
  };

  // Loads and saves share one in-flight count so an overlapping reload cannot
  // clear the busy flag while a save is still writing.
  int _inFlight = 0;
  bool get _busy => _inFlight > 0;

  // Bumped when a clean draft is (re)loaded so the text fields, whose
  // `initialValue` is ignored after mount, are rebuilt with the loaded value.
  int _generation = 0;

  String? _error;
  String? _status;

  @override
  void initState() {
    super.initState();
    unawaited(_loadAll());
  }

  void _decrementInFlight() {
    if (!mounted) return;
    setState(() {
      if (_inFlight > 0) _inFlight--;
    });
  }

  Future<void> _loadAll() async {
    setState(() {
      _inFlight++;
      _error = null;
    });
    Future<void> load(String key) async {
      try {
        final values = await widget.client.settingsGet(key);
        if (!mounted) return;
        setState(() => _drafts[key] = _Draft(values));
      } on Object catch (e) {
        if (!mounted) return;
        setState(() {
          _drafts[key] = _Draft.unavailable();
          _error = e is DaemonClientException
              ? userSafeConnectionError(e, context: 'settings.load:$key')
              : 'Settings could not be loaded.';
        });
      }
    }

    try {
      await Future.wait(<Future<void>>[
        for (final key in _kSectionKeys) load(key),
      ]);
    } finally {
      if (mounted) setState(() => _generation++);
      _decrementInFlight();
    }
  }

  /// Edit one draft field in memory; nothing reaches the daemon until Save.
  void _edit(String key, String field, Object? value) {
    final draft = _drafts[key]!;
    if (!draft.loaded) return;
    setState(() {
      draft.values = Map<String, dynamic>.from(draft.values)..[field] = value;
      _status = null;
    });
  }

  Future<void> _save(String key) async {
    final draft = _drafts[key]!;
    if (!draft.loaded || _busy) return;
    setState(() {
      _inFlight++;
      _error = null;
      _status = null;
    });
    try {
      final prepared = _prepare(key, draft.values);
      if (prepared.error != null) {
        setState(() => _error = prepared.error);
        return;
      }
      final updated = prepared.values!;
      final ok = await widget.client.settingsSet(key, updated);
      if (!mounted) return;
      setState(() {
        _drafts[key] = _Draft(updated);
        _status = ok ? 'Settings saved.' : 'Settings were not saved.';
      });
    } on DaemonClientException catch (e) {
      if (mounted) {
        setState(
          () =>
              _error = userSafeConnectionError(e, context: 'settings.set:$key'),
        );
      }
    } finally {
      if (mounted) _decrementInFlight();
    }
  }

  // --------------------------------------------------------------------------
  // Build
  // --------------------------------------------------------------------------

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(title: const Text('Companion Avatars')),
      body: SingleChildScrollView(
        padding: const EdgeInsets.all(16),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: <Widget>[
            _buildCard(
              'stage-model',
              'Stage Model',
              'Save stage model',
              <Widget>[
                _textField(
                  label: 'Model id',
                  value: _string(_drafts['stage-model']!.values['modelId']),
                  enabled: _enabled('stage-model'),
                  onChanged: (text) =>
                      _edit('stage-model', 'modelId', text.trim()),
                ),
                Text(
                  _catalogSummary(_drafts['stage-model']!.values['catalog']),
                  style: Theme.of(context).textTheme.bodySmall,
                ),
              ],
            ),
            _buildCard('live2d', 'Live2D', 'Save Live2D', <Widget>[
              _switchTile(
                'live2d',
                'live2dDisableFocus',
                'Disable focus (eye/head tracking)',
                fallback: false,
              ),
              _doubleField(
                label: 'Follow speed',
                value: _drafts['live2d']!.values['live2dFollowSpeed'],
                min: 0,
                max: 1,
                fallback: 0.5,
                enabled: _enabled('live2d'),
                onChanged: (v) => _edit('live2d', 'live2dFollowSpeed', v),
              ),
              _switchTile(
                'live2d',
                'live2dIdleAnimationEnabled',
                'Idle animation',
                fallback: true,
              ),
              _switchTile(
                'live2d',
                'live2dAutoBlinkEnabled',
                'Auto blink',
                fallback: true,
              ),
              _switchTile(
                'live2d',
                'live2dForceAutoBlinkEnabled',
                'Force auto blink',
                fallback: false,
              ),
              _switchTile(
                'live2d',
                'live2dShadowEnabled',
                'Drop shadow',
                fallback: true,
              ),
              _intField(
                label: 'Max FPS (0 = unlimited)',
                value: _drafts['live2d']!.values['live2dMaxFps'],
                min: 0,
                max: 100000,
                fallback: 0,
                enabled: _enabled('live2d'),
                onChanged: (v) => _edit('live2d', 'live2dMaxFps', v),
              ),
              const SizedBox(height: 8),
              const Text(
                'MAGIC motion',
                style: TextStyle(fontWeight: FontWeight.w500),
              ),
              _choiceField(
                label: 'MAGIC profile',
                value: _string(_drafts['live2d']!.values['profileId']),
                options: _live2dMagicProfileIds,
                enabled: _enabled('live2d'),
                onChanged: (v) => _edit('live2d', 'profileId', v),
              ),
              _switchTile(
                'live2d',
                'enabled',
                'MAGIC motion enabled',
                fallback: false,
              ),
              _enabledModelsField(),
              _switchTile(
                'live2d',
                'speechDynamicsEnabled',
                'Speech dynamics',
                fallback: true,
              ),
              _doubleField(
                label: 'MAGIC intensity',
                value: _drafts['live2d']!.values['intensity'],
                min: 0.1,
                max: 1,
                fallback: 1,
                enabled: _enabled('live2d'),
                onChanged: (v) => _edit('live2d', 'intensity', v),
              ),
              _switchTile(
                'live2d',
                'skipMouthOpen',
                'Skip mouth-open in MAGIC poses',
                fallback: true,
              ),
              _switchTile(
                'live2d',
                'forceViewTarget',
                'Force view target in MAGIC poses',
                fallback: true,
              ),
            ]),
            _buildCard('spine', 'Spine', 'Save Spine', <Widget>[
              _intField(
                label: 'Max FPS (0 = unlimited)',
                value: _drafts['spine']!.values['maxFps'],
                min: 0,
                max: 100000,
                fallback: 0,
                enabled: _enabled('spine'),
                onChanged: (v) => _edit('spine', 'maxFps', v),
              ),
              _doubleField(
                label: 'Render scale',
                value: _drafts['spine']!.values['renderScale'],
                min: 0.1,
                max: 8,
                fallback: 1,
                enabled: _enabled('spine'),
                onChanged: (v) => _edit('spine', 'renderScale', v),
              ),
              _doubleField(
                label: 'Mix duration (s)',
                value: _drafts['spine']!.values['mixDuration'],
                min: 0,
                max: 60,
                fallback: 0.2,
                enabled: _enabled('spine'),
                onChanged: (v) => _edit('spine', 'mixDuration', v),
              ),
              _doubleField(
                label: 'Animation speed',
                value: _drafts['spine']!.values['animationSpeed'],
                min: 0,
                max: 16,
                fallback: 1,
                enabled: _enabled('spine'),
                onChanged: (v) => _edit('spine', 'animationSpeed', v),
              ),
              _switchTile(
                'spine',
                'idleAnimationEnabled',
                'Idle animation',
                fallback: true,
              ),
              ..._positionScaleFields('spine', 'scalePos'),
            ]),
            _buildCard('mmd', 'MMD', 'Save MMD', <Widget>[
              _switchTile(
                'mmd',
                'mmdIdleAnimationEnabled',
                'Idle animation',
                fallback: true,
              ),
              _doubleField(
                label: 'MMD render scale',
                value: _drafts['mmd']!.values['mmdRenderScale'],
                min: 0.1,
                max: 8,
                fallback: 1,
                enabled: _enabled('mmd'),
                onChanged: (v) => _edit('mmd', 'mmdRenderScale', v),
              ),
            ]),
            _buildCard(
              'positioning',
              'Positioning',
              'Save positioning',
              <Widget>[
                Text(
                  _positioningSummary(_drafts['positioning']!.values['models']),
                  style: Theme.of(context).textTheme.bodySmall,
                ),
              ],
            ),
            _buildCard(
              'stage-window',
              'Stage Window',
              'Save stage window',
              <Widget>[
                _switchTile(
                  'stage-window',
                  'visible',
                  'Visible',
                  fallback: true,
                ),
                _doubleField(
                  label: 'Window width (px)',
                  value: _drafts['stage-window']!.values['width'],
                  min: 200,
                  max: 100000,
                  fallback: 450,
                  enabled: _enabled('stage-window'),
                  onChanged: (v) => _edit('stage-window', 'width', v),
                ),
                _doubleField(
                  label: 'Window height (px)',
                  value: _drafts['stage-window']!.values['height'],
                  min: 200,
                  max: 100000,
                  fallback: 600,
                  enabled: _enabled('stage-window'),
                  onChanged: (v) => _edit('stage-window', 'height', v),
                ),
                _optionalOffsetField(
                  'stage-window',
                  'x',
                  'Window X (px, blank = unset)',
                ),
                _optionalOffsetField(
                  'stage-window',
                  'y',
                  'Window Y (px, blank = unset)',
                ),
              ],
            ),
            if (_error != null)
              Padding(
                padding: const EdgeInsets.only(top: 8),
                child: Text(
                  _error!,
                  style: TextStyle(color: Theme.of(context).colorScheme.error),
                ),
              ),
            if (_status != null)
              Padding(
                padding: const EdgeInsets.only(top: 8),
                child: Text(_status!),
              ),
          ],
        ),
      ),
    );
  }

  bool _enabled(String key) => _drafts[key]!.loaded && !_busy;

  Widget _buildCard(
    String key,
    String title,
    String saveLabel,
    List<Widget> children,
  ) {
    final draft = _drafts[key]!;
    return Card(
      margin: const EdgeInsets.only(bottom: 12),
      child: Padding(
        padding: const EdgeInsets.all(12),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: <Widget>[
            Text(title, style: const TextStyle(fontWeight: FontWeight.bold)),
            const SizedBox(height: 8),
            ...children,
            const SizedBox(height: 8),
            Align(
              alignment: Alignment.centerRight,
              child: FilledButton(
                onPressed: (draft.loaded && !_busy) ? () => _save(key) : null,
                child: Text(saveLabel),
              ),
            ),
          ],
        ),
      ),
    );
  }

  Widget _textField({
    required String label,
    required String value,
    required bool enabled,
    required ValueChanged<String> onChanged,
  }) {
    return KeyedSubtree(
      key: ValueKey<String>('$label-$_generation'),
      child: TextFormField(
        key: ValueKey<String>('field-$label'),
        enabled: enabled,
        initialValue: value,
        decoration: InputDecoration(labelText: label),
        onChanged: onChanged,
      ),
    );
  }

  Widget _switchTile(
    String key,
    String field,
    String label, {
    required bool fallback,
  }) {
    final value = _drafts[key]!.values[field];
    return SwitchListTile(
      contentPadding: EdgeInsets.zero,
      value: value is bool ? value : fallback,
      onChanged: _enabled(key) ? (v) => _edit(key, field, v) : null,
      title: Text(label),
    );
  }

  Widget _choiceField({
    required String label,
    required String value,
    required List<String> options,
    required bool enabled,
    required ValueChanged<String> onChanged,
  }) {
    final current = options.contains(value) ? value : options.first;
    return Padding(
      padding: const EdgeInsets.only(bottom: 8),
      child: DropdownButtonFormField<String>(
        key: ValueKey<String>('field-$label'),
        // ignore: deprecated_member_use — tracks edits, not initialValue.
        value: current,
        decoration: InputDecoration(labelText: label),
        items: <DropdownMenuItem<String>>[
          for (final option in options)
            DropdownMenuItem<String>(value: option, child: Text(option)),
        ],
        onChanged: enabled
            ? (String? selected) {
                if (selected != null) onChanged(selected);
              }
            : null,
      ),
    );
  }

  Widget _doubleField({
    required String label,
    required Object? value,
    required double min,
    required double max,
    required double fallback,
    required bool enabled,
    required ValueChanged<double> onChanged,
  }) {
    return KeyedSubtree(
      key: ValueKey<String>('$label-$_generation'),
      child: TextFormField(
        key: ValueKey<String>('field-$label'),
        enabled: enabled,
        initialValue: _fmt(_clampNum(value, min, max, fallback)),
        keyboardType: const TextInputType.numberWithOptions(
          decimal: true,
          signed: true,
        ),
        inputFormatters: <TextInputFormatter>[
          FilteringTextInputFormatter.allow(RegExp(r'[0-9.\-]')),
        ],
        decoration: InputDecoration(labelText: label),
        onChanged: (text) {
          final parsed = double.tryParse(text);
          if (parsed != null && parsed.isFinite) {
            onChanged(parsed.clamp(min, max).toDouble());
          }
        },
      ),
    );
  }

  Widget _intField({
    required String label,
    required Object? value,
    required int min,
    required int max,
    required int fallback,
    required bool enabled,
    required ValueChanged<int> onChanged,
  }) {
    return KeyedSubtree(
      key: ValueKey<String>('$label-$_generation'),
      child: TextFormField(
        key: ValueKey<String>('field-$label'),
        enabled: enabled,
        initialValue: _fmt(
          _clampNum(value, min.toDouble(), max.toDouble(), fallback.toDouble()),
        ),
        keyboardType: TextInputType.number,
        inputFormatters: <TextInputFormatter>[
          FilteringTextInputFormatter.digitsOnly,
        ],
        decoration: InputDecoration(labelText: label),
        onChanged: (text) {
          final parsed = int.tryParse(text);
          if (parsed != null) onChanged(parsed.clamp(min, max));
        },
      ),
    );
  }

  /// Optional pixel offset (`x`/`y`): blank writes `null` ("let the
  /// compositor place it"), a finite numeric is clamped into range.
  Widget _optionalOffsetField(String key, String field, String label) {
    final raw = _drafts[key]!.values[field];
    final initial = raw is num && raw.isFinite ? _fmt(raw.toDouble()) : '';
    return KeyedSubtree(
      key: ValueKey<String>('$label-$_generation'),
      child: TextFormField(
        key: ValueKey<String>('field-$label'),
        enabled: _enabled(key),
        initialValue: initial,
        keyboardType: const TextInputType.numberWithOptions(
          decimal: true,
          signed: true,
        ),
        inputFormatters: <TextInputFormatter>[
          FilteringTextInputFormatter.allow(RegExp(r'[0-9.\-]')),
        ],
        decoration: InputDecoration(labelText: label),
        onChanged: (text) {
          final trimmed = text.trim();
          if (trimmed.isEmpty) {
            _edit(key, field, null);
            return;
          }
          final parsed = double.tryParse(trimmed);
          if (parsed != null && parsed.isFinite) {
            _edit(key, field, parsed.clamp(-100000, 100000).toDouble());
          }
        },
      ),
    );
  }

  /// The nested `{x, y, scale}` placement Spine persists under [field]. Each
  /// axis is clamped independently; the other axes and unknown keys survive.
  List<Widget> _positionScaleFields(String key, String field) {
    final raw = _drafts[key]!.values[field];
    final pos = raw is Map
        ? Map<String, dynamic>.from(raw)
        : <String, dynamic>{};
    final widgets = <Widget>[
      const SizedBox(height: 4),
      const Text('Placement', style: TextStyle(fontWeight: FontWeight.w500)),
    ];
    void editAxis(String axis, double v) {
      final next = Map<String, dynamic>.from(pos)..[axis] = v;
      _edit(key, field, next);
    }

    widgets.add(
      _doubleField(
        label: 'Offset X (px)',
        value: pos['x'],
        min: -100000,
        max: 100000,
        fallback: 0,
        enabled: _enabled(key),
        onChanged: (v) => editAxis('x', v),
      ),
    );
    widgets.add(
      _doubleField(
        label: 'Offset Y (px)',
        value: pos['y'],
        min: -100000,
        max: 100000,
        fallback: 0,
        enabled: _enabled(key),
        onChanged: (v) => editAxis('y', v),
      ),
    );
    widgets.add(
      _doubleField(
        label: 'Scale',
        value: pos['scale'],
        min: 0.1,
        max: 8,
        fallback: 1,
        enabled: _enabled(key),
        onChanged: (v) => editAxis('scale', v),
      ),
    );
    return widgets;
  }

  /// JSON editor for the MAGIC per-model overrides (`modelId -> enabled`).
  /// An empty editor means no overrides; invalid JSON or a non-map is
  /// rejected in [_prepare] before anything is written.
  Widget _enabledModelsField() {
    final raw = _drafts['live2d']!.values['enabledModels'];
    final initial = raw is Map ? _fmtEnabledModels(raw) : '{}';
    return KeyedSubtree(
      key: ValueKey<String>('enabledModels-$_generation'),
      child: TextFormField(
        key: const ValueKey<String>('field-enabledModels'),
        enabled: _enabled('live2d'),
        initialValue: initial,
        maxLines: 3,
        decoration: const InputDecoration(
          labelText: 'MAGIC per-model enabled (JSON object)',
        ),
        onChanged: (text) => _edit('live2d', 'enabledModelsRaw', text),
      ),
    );
  }

  static String _fmtEnabledModels(Map<dynamic, dynamic> raw) {
    final entries = <String>[
      for (final entry in raw.entries)
        '${jsonEncode(entry.key.toString())}: ${entry.value == true}',
    ];
    return '{${entries.join(', ')}}';
  }

  // --------------------------------------------------------------------------
  // Fail-closed validation + numeric clamp (pure)
  // --------------------------------------------------------------------------

  ({Map<String, dynamic>? values, String? error}) _prepare(
    String key,
    Map<String, dynamic> source,
  ) {
    final values = Map<String, dynamic>.from(source);
    String? fail() =>
        'Some values are invalid. Check each field and try again.';

    switch (key) {
      case 'stage-model':
        if (values.containsKey('modelId') && values['modelId'] is! String) {
          return (values: null, error: fail());
        }
      case 'live2d':
        if (!_checkBool(values, 'live2dDisableFocus') ||
            !_checkBool(values, 'live2dIdleAnimationEnabled') ||
            !_checkBool(values, 'live2dAutoBlinkEnabled') ||
            !_checkBool(values, 'live2dForceAutoBlinkEnabled') ||
            !_checkBool(values, 'live2dShadowEnabled') ||
            !_checkBool(values, 'enabled') ||
            !_checkBool(values, 'speechDynamicsEnabled') ||
            !_checkBool(values, 'skipMouthOpen') ||
            !_checkBool(values, 'forceViewTarget')) {
          return (values: null, error: fail());
        }
        if (values.containsKey('profileId') &&
            (values['profileId'] is! String ||
                !_live2dMagicProfileIds.contains(values['profileId']))) {
          return (values: null, error: fail());
        }
        final enabledModels = _prepareEnabledModels(values);
        if (enabledModels == null) return (values: null, error: fail());
        values['enabledModels'] = enabledModels;
        values.remove('enabledModelsRaw');
        values['live2dFollowSpeed'] = _clampNum(
          values['live2dFollowSpeed'],
          0,
          1,
          0.5,
        );
        values['intensity'] = _clampNum(values['intensity'], 0.1, 1, 1);
        values['live2dMaxFps'] = _clampInt(
          values['live2dMaxFps'],
          0,
          100000,
          0,
        );
      case 'spine':
        if (!_checkBool(values, 'idleAnimationEnabled')) {
          return (values: null, error: fail());
        }
        values['maxFps'] = _clampInt(values['maxFps'], 0, 100000, 0);
        values['renderScale'] = _clampNum(values['renderScale'], 0.1, 8, 1);
        values['mixDuration'] = _clampNum(values['mixDuration'], 0, 60, 0.2);
        values['animationSpeed'] = _clampNum(
          values['animationSpeed'],
          0,
          16,
          1,
        );
        final pos = _clampPositionScale(values['scalePos']);
        if (pos == null) return (values: null, error: fail());
        values['scalePos'] = pos;
      case 'mmd':
        if (!_checkBool(values, 'mmdIdleAnimationEnabled')) {
          return (values: null, error: fail());
        }
        values['mmdRenderScale'] = _clampNum(
          values['mmdRenderScale'],
          0.1,
          8,
          1,
        );
      case 'stage-window':
        if (!_checkBool(values, 'visible')) {
          return (values: null, error: fail());
        }
        values['width'] = _clampNum(values['width'], 200, 100000, 450);
        values['height'] = _clampNum(values['height'], 200, 100000, 600);
        for (final field in const <String>['x', 'y']) {
          final raw = values[field];
          if (raw == null) continue;
          if (raw is! num || !raw.isFinite) {
            return (values: null, error: fail());
          }
          values[field] = raw.clamp(-100000, 100000).toDouble();
        }
      case 'positioning':
        if (values.containsKey('models') && values['models'] is! Map) {
          return (values: null, error: fail());
        }
    }
    return (values: values, error: null);
  }

  bool _checkBool(Map<String, dynamic> values, String field) =>
      !values.containsKey(field) || values[field] is bool;

  /// Resolve the MAGIC overrides for save. The editor writes its raw JSON
  /// text under `enabledModelsRaw`; without an edit, the loaded map stands.
  /// Returns `null` on invalid JSON, a non-map, or a non-bool value.
  Map<String, dynamic>? _prepareEnabledModels(Map<String, dynamic> values) {
    if (!values.containsKey('enabledModelsRaw')) {
      final raw = values['enabledModels'];
      if (raw == null) return <String, dynamic>{};
      if (raw is! Map) return null;
      for (final value in raw.values) {
        if (value is! bool) return null;
      }
      return Map<String, dynamic>.from(raw);
    }
    final text = values['enabledModelsRaw'];
    if (text is! String) return null;
    final trimmed = text.trim();
    if (trimmed.isEmpty) return <String, dynamic>{};
    final Object? decoded;
    try {
      decoded = jsonDecode(trimmed);
    } on FormatException {
      return null;
    }
    if (decoded is! Map<String, dynamic>) return null;
    for (final value in decoded.values) {
      if (value is! bool) return null;
    }
    return decoded;
  }

  /// A present `scalePos` must be a map; absent yields the daemon default.
  /// Returns `null` only when the present value is the wrong type.
  Map<String, dynamic>? _clampPositionScale(Object? raw) {
    if (raw == null) {
      return <String, dynamic>{'x': 0.0, 'y': 0.0, 'scale': 1.0};
    }
    if (raw is! Map) return null;
    final pos = Map<String, dynamic>.from(raw);
    pos['x'] = _clampNum(pos['x'], -100000, 100000, 0);
    pos['y'] = _clampNum(pos['y'], -100000, 100000, 0);
    pos['scale'] = _clampNum(pos['scale'], 0.1, 8, 1);
    return pos;
  }

  static double _clampNum(
    Object? value,
    double min,
    double max,
    double fallback,
  ) {
    if (value is num && value.isFinite) return value.clamp(min, max).toDouble();
    return fallback;
  }

  static int _clampInt(Object? value, int min, int max, int fallback) {
    if (value is num && value.isFinite) return value.clamp(min, max).toInt();
    return fallback;
  }

  static String _string(Object? value) => value is String ? value : '';

  static String _fmt(double value) => value == value.roundToDouble()
      ? value.toStringAsFixed(0)
      : value.toString();

  static String _catalogSummary(Object? catalog) =>
      catalog is List ? 'Known models: ${catalog.length}' : 'Known models: 0';

  static String _positioningSummary(Object? models) => models is Map
      ? 'Per-model placements: ${models.length}'
      : 'Per-model placements: 0';
}
