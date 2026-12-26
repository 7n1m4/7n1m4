// SPDX-License-Identifier: MIT

import 'dart:async';

import 'package:material_ui/material_ui.dart';
import 'package:flutter/services.dart';

import '../../connection/connection_error.dart';
import '../../daemon_client/daemon_client.dart';

sealed class _Field {
  const _Field(this.name, this.label);

  final String name;
  final String label;
}

class _Flag extends _Field {
  const _Flag(super.name, super.label, {this.fallback = true});

  final bool fallback;

  bool display(Object? value) => value is bool ? value : fallback;
}

// These are editor bounds, not the tighter playback limits. The same rules
// apply to loaded values, typed edits and untouched fields on a whole-row save.
class _Number extends _Field {
  const _Number(
    super.name,
    super.label,
    this.min,
    this.max,
    this.fallback, {
    this.integer = false,
  });

  const _Number.fps(String name)
      : this(name, 'Max FPS (0 = unlimited)', 0, 100000, 0, integer: true);

  const _Number.scale(String name, String label) : this(name, label, 0.1, 8, 1);

  final double min;
  final double max;
  final double fallback;
  final bool integer;

  double _bounded(Object? value) => value is num && value.isFinite
      ? value.clamp(min, max).toDouble()
      : fallback;

  String display(Object? value) {
    final number = _bounded(value);
    return number == number.roundToDouble()
        ? number.toStringAsFixed(0)
        : number.toString();
  }

  num stored(Object? value) {
    final number = _bounded(value);
    return integer ? number.toInt() : number;
  }
}

const _placement = <_Number>[
  _Number('x', 'Offset X (px)', -100000, 100000, 0),
  _Number('y', 'Offset Y (px)', -100000, 100000, 0),
  _Number.scale('scale', 'Scale'),
];

enum _Section {
  model('stage-model', 'Stage Model', 'Save stage model'),
  live2d('live2d', 'Live2D', 'Save Live2D', [
    _Flag('live2dDisableFocus', 'Disable focus (eye/head tracking)', fallback: false),
    _Number('live2dFollowSpeed', 'Follow speed', 0, 1, 0.5),
    _Flag('live2dIdleAnimationEnabled', 'Idle animation'),
    _Flag('live2dAutoBlinkEnabled', 'Auto blink'),
    _Flag('live2dForceAutoBlinkEnabled', 'Force auto blink', fallback: false),
    _Flag('live2dShadowEnabled', 'Drop shadow'),
    _Number.fps('live2dMaxFps'),
  ]),
  spine('spine', 'Spine', 'Save Spine', [
    _Number.fps('maxFps'),
    _Number.scale('renderScale', 'Render scale'),
    _Number('mixDuration', 'Mix duration (s)', 0, 60, 0.2),
    _Number('animationSpeed', 'Animation speed', 0, 16, 1),
    _Flag('idleAnimationEnabled', 'Idle animation'),
  ]),
  mmd('mmd', 'MMD', 'Save MMD', [
    _Flag('mmdIdleAnimationEnabled', 'Idle animation'),
    _Number.scale('mmdRenderScale', 'MMD render scale'),
  ]),
  positioning('positioning', 'Positioning', 'Save positioning'),
  window('stage-window', 'Stage Window', 'Save stage window', [
    _Flag('visible', 'Visible'),
  ]);

  const _Section(this.key, this.title, this.saveLabel, [this.fields = const []]);

  final String key;
  final String title;
  final String saveLabel;
  final List<_Field> fields;

  // Preserve opaque siblings. Missing flags stay absent; a wrong type is not
  // permission to overwrite a stored value with its display fallback.
  Map<String, dynamic>? prepare(Map<String, dynamic> draft) {
    if (this == model && draft.containsKey('modelId') && draft['modelId'] is! String) {
      return null;
    }
    if (this == positioning && draft.containsKey('models') && draft['models'] is! Map) {
      return null;
    }
    final row = Map<String, dynamic>.of(draft);
    for (final field in fields) {
      final name = field.name;
      switch (field) {
        case _Flag():
          if (row.containsKey(name) && row[name] is! bool) return null;
        case _Number():
          row[name] = field.stored(row[name]);
      }
    }
    if (this == spine) {
      final raw = row['scalePos'];
      if (raw != null && raw is! Map) return null;
      final pos = raw is Map ? Map<String, dynamic>.from(raw) : <String, dynamic>{};
      for (final axis in _placement) {
        pos[axis.name] = axis.stored(pos[axis.name]);
      }
      row['scalePos'] = pos;
    }
    return row;
  }
}

class AvatarModelSettingsEditor extends StatefulWidget {
  const AvatarModelSettingsEditor({super.key, required this.client});

  final DaemonClient client;

  @override
  State<AvatarModelSettingsEditor> createState() =>
      _AvatarModelSettingsEditorState();
}

class _AvatarModelSettingsEditorState extends State<AvatarModelSettingsEditor> {
  // An absent draft is unavailable. Only the initial load and one explicit
  // save at a time can be in progress.
  final _drafts = <_Section, Map<String, dynamic>>{};
  bool _busy = true;

  String? _error;
  String? _status;

  @override
  void initState() {
    super.initState();
    unawaited(_loadAll());
  }

  Future<void> _loadAll() async {
    Future<void> load(_Section section) async {
      try {
        final values = await widget.client.settingsGet(section.key);
        if (!mounted) return;
        setState(() => _drafts[section] = Map<String, dynamic>.of(values));
      } on Object catch (e) {
        if (!mounted) return;
        setState(() {
          _error = e is DaemonClientException
              ? userSafeConnectionError(e, context: 'settings.load:${section.key}')
              : 'Settings could not be loaded.';
        });
      }
    }

    await Future.wait(_Section.values.map(load));
    if (mounted) setState(() => _busy = false);
  }

  void _edit(_Section section, String name, Object? value) {
    setState(() {
      _drafts[section]![name] = value;
      _status = null;
    });
  }

  Future<void> _save(_Section section) async {
    final draft = _drafts[section];
    if (draft == null || _busy) return;
    final updated = section.prepare(draft);
    if (updated == null) {
      setState(() {
        _error = 'Some values are invalid. Check each field and try again.';
        _status = null;
      });
      return;
    }
    setState(() {
      _busy = true;
      _error = null;
      _status = null;
    });
    try {
      final ok = await widget.client.settingsSet(section.key, updated);
      if (!mounted) return;
      setState(() {
        draft.addAll(updated);
        _status = ok ? 'Settings saved.' : 'Settings were not saved.';
      });
    } on DaemonClientException catch (e) {
      if (mounted) {
        setState(() {
          _error = userSafeConnectionError(e, context: 'settings.set:${section.key}');
        });
      }
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(title: const Text('Companion Avatars')),
      body: SingleChildScrollView(
        padding: const EdgeInsets.all(16),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: <Widget>[
            for (final section in _Section.values) _buildCard(section),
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

  Widget _buildCard(_Section section) {
    final draft = _drafts[section];
    final enabled = draft != null && !_busy;
    return Card(
      margin: const EdgeInsets.only(bottom: 12),
      child: Padding(
        padding: const EdgeInsets.all(12),
        child: Column(
          // TextFormField reads initialValue only at mount. Replace the
          // disabled placeholders once, never while editing or saving.
          key: ValueKey<bool>(draft != null),
          crossAxisAlignment: CrossAxisAlignment.start,
          children: <Widget>[
            Text(section.title, style: const TextStyle(fontWeight: FontWeight.bold)),
            const SizedBox(height: 8),
            if (section == _Section.model) ...[
              TextFormField(
                key: const ValueKey<String>('field-Model id'),
                enabled: enabled,
                initialValue: _string(draft?['modelId']),
                decoration: const InputDecoration(labelText: 'Model id'),
                onChanged: (text) => _edit(section, 'modelId', text.trim()),
              ),
              Text(
                _catalogSummary(draft?['catalog']),
                style: Theme.of(context).textTheme.bodySmall,
              ),
            ],
            for (final field in section.fields)
              switch (field) {
                _Flag() => SwitchListTile(
                  contentPadding: EdgeInsets.zero,
                  value: field.display(draft?[field.name]),
                  onChanged: enabled ? (v) => _edit(section, field.name, v) : null,
                  title: Text(field.label),
                ),
                _Number() => _numberField(section, field, enabled),
              },
            if (section == _Section.spine) ...[
              const SizedBox(height: 4),
              const Text('Placement', style: TextStyle(fontWeight: FontWeight.w500)),
              for (final axis in _placement)
                _numberField(section, axis, enabled, placement: true),
            ],
            if (section == _Section.positioning)
              Text(
                _positioningSummary(draft?['models']),
                style: Theme.of(context).textTheme.bodySmall,
              ),
            const SizedBox(height: 8),
            Align(
              alignment: Alignment.centerRight,
              child: FilledButton(
                onPressed: enabled ? () => _save(section) : null,
                child: Text(section.saveLabel),
              ),
            ),
          ],
        ),
      ),
    );
  }

  static final _decimal = FilteringTextInputFormatter.allow(RegExp(r'[0-9.\-]'));

  Widget _numberField(
    _Section section,
    _Number field,
    bool enabled, {
    bool placement = false,
  }) {
    final draft = _drafts[section];
    final Object? source = placement && draft != null ? draft['scalePos'] : draft;
    return TextFormField(
      key: ValueKey<String>('field-${field.label}'),
      enabled: enabled,
      initialValue: field.display(source is Map ? source[field.name] : null),
      keyboardType: field.integer
          ? TextInputType.number
          : const TextInputType.numberWithOptions(decimal: true, signed: true),
      inputFormatters: <TextInputFormatter>[
        field.integer ? FilteringTextInputFormatter.digitsOnly : _decimal,
      ],
      decoration: InputDecoration(labelText: field.label),
      onChanged: (text) {
        final parsed = field.integer ? int.tryParse(text) : double.tryParse(text);
        if (parsed == null || !parsed.isFinite) return;
        final value = field.stored(parsed);
        if (placement) {
          final raw = draft!['scalePos'];
          final pos = raw is Map ? Map<String, dynamic>.from(raw) : <String, dynamic>{};
          pos[field.name] = value;
          _edit(section, 'scalePos', pos);
        } else {
          _edit(section, field.name, value);
        }
      },
    );
  }

  static String _string(Object? value) => value is String ? value : '';

  static String _catalogSummary(Object? catalog) =>
      catalog is List ? 'Known models: ${catalog.length}' : 'Known models: 0';

  static String _positioningSummary(Object? models) => models is Map
      ? 'Per-model placements: ${models.length}'
      : 'Per-model placements: 0';
}
