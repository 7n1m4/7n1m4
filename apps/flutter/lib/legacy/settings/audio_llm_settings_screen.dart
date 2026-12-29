// SPDX-License-Identifier: MIT

import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../../connection/connection_error.dart';
import '../../daemon_client/daemon_client.dart';
import '../../features/providers/provider_policy.dart';

/// Settings surface for daemon-owned audio device + local LLM + consciousness
/// (LLM provider) selection. All reads/writes go through `settings.get` /
/// `settings.set`; nothing is persisted locally.
class AudioLlmSettingsScreen extends StatefulWidget {
  const AudioLlmSettingsScreen({super.key, required this.client});

  final DaemonClient client;

  @override
  State<AudioLlmSettingsScreen> createState() => _AudioLlmSettingsScreenState();
}

enum _Kind { text, integer, number }

final class _Field {
  _Field(this.key, String label, [this.kind = _Kind.text])
    : decoration = InputDecoration(labelText: label);

  final String key;
  final InputDecoration decoration;
  final _Kind kind;
  final controller = TextEditingController();

  // Blank numbers keep their last saved values. Blank text clears the field.
  String? apply(Map<String, dynamic> updated) {
    final text = controller.text.trim();
    if (kind == _Kind.text) {
      if (key == 'activeProvider' && controller.text == updated[key]) return null;
      if (key == 'activeProvider' && text.isNotEmpty && !isProviderSelector(text)) {
        return 'Choose a local or OpenAI-compatible provider.';
      }
      updated[key] = text;
    } else if (text.isNotEmpty) {
      final integer = kind == _Kind.integer;
      final value = integer ? int.tryParse(text) : double.tryParse(text);
      if (value == null || !value.isFinite) {
        final expected = integer ? 'an integer' : 'a number';
        return '${decoration.labelText} must be $expected.';
      }
      updated[key] = value;
    }
    return null;
  }
}

final class _Section {
  _Section(this.key, this.title, this.saveLabel, this.fields);

  final String key;
  final String title;
  final String saveLabel;
  final List<_Field> fields;
  Map<String, dynamic>? saved;

  bool get audio => key == 'audio-device';
}

class _AudioLlmSettingsScreenState extends State<AudioLlmSettingsScreen> {
  final _sections = [
    _Section('audio-device', 'Audio device', 'Save audio device', [
      _Field('selectedInputDevice', 'Input device ID'),
      _Field('selectedOutputDevice', 'Output device ID'),
    ]),
    _Section('local-llm', 'Local LLM', 'Save local LLM', [
      _Field('modelPath', 'GGUF model path'),
      _Field('contextSize', 'Context size', _Kind.integer),
      _Field('temperature', 'Temperature', _Kind.number),
      _Field('maxTokens', 'Max tokens', _Kind.integer),
      _Field('gpuLayers', 'GPU layers', _Kind.integer),
    ]),
    _Section('consciousness', 'Consciousness (LLM provider)', 'Save consciousness', [
      _Field('activeProvider', 'Active provider ID'),
      _Field('activeModel', 'Active model ID'),
      _Field('activeCustomModel', 'Custom model name'),
    ]),
  ];
  bool _audioInputEnabled = true;
  bool _busy = false;
  String? _error;
  String? _status;

  @override
  void initState() {
    super.initState();
    unawaited(_load());
  }

  @override
  void dispose() {
    for (final section in _sections) {
      for (final field in section.fields) {
        field.controller.dispose();
      }
    }
    super.dispose();
  }

  void _feedback({bool busy = false, String? error, String? status}) {
    setState(() {
      _busy = busy;
      _error = error;
      _status = status;
    });
  }

  Future<void> _load() async {
    _feedback(busy: true);
    String? firstError;
    for (final section in _sections) {
      try {
        final values = await widget.client.settingsGet(section.key);
        if (!mounted) return;
        // A malformed switch must not make the default writable or expose
        // device names from a failed read. Only complete sections can save.
        if (section.audio) {
          _audioInputEnabled = values.containsKey('inputEnabled')
              ? values['inputEnabled'] as bool
              : true;
        }
        for (final field in section.fields) {
          field.controller.text = values[field.key]?.toString() ?? '';
        }
        section.saved = values;
      } on Object catch (e) {
        if (!mounted) return;
        firstError ??= e is DaemonClientException
            ? userSafeConnectionError(e, context: 'settings.load:audio-llm')
            : 'Settings could not be loaded.';
      }
    }
    _feedback(error: firstError);
  }

  Future<void> _save(_Section section) async {
    final saved = section.saved;
    if (saved == null) {
      _feedback(error: 'Settings not loaded yet.');
      return;
    }
    final updated = <String, dynamic>{
      ...saved,
      if (section.audio) 'inputEnabled': _audioInputEnabled,
    };
    for (final field in section.fields) {
      final error = field.apply(updated);
      if (error != null) {
        _feedback(error: error);
        return;
      }
    }
    prepareProviderPatch(section.key, saved, updated);
    _feedback(busy: true);
    try {
      final ok = await widget.client.settingsSet(section.key, updated);
      if (!mounted) return;
      if (ok) {
        final values = {...saved, ...updated};
        section.saved = values;
        if (section.key == 'consciousness') {
          for (final field in section.fields) {
            field.controller.text = values[field.key]?.toString() ?? '';
          }
        }
        _feedback(status: '${section.key} settings saved.');
      } else {
        _feedback(error: 'Could not save ${section.key} settings.');
      }
    } on Object catch (e) {
      if (!mounted) return;
      _feedback(
        error: e is DaemonClientException
            ? userSafeConnectionError(e, context: 'settings.set:${section.key}')
            : 'Settings could not be saved.',
      );
    }
  }

  Widget _card(_Section section) => Card(
    child: Padding(
      padding: const EdgeInsets.all(12),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(section.title, style: const TextStyle(fontWeight: FontWeight.bold)),
          const SizedBox(height: 8),
          for (final field in section.fields)
            TextField(
              enabled: !_busy,
              controller: field.controller,
              keyboardType: field.kind == _Kind.text ? null : TextInputType.number,
              decoration: field.decoration,
            ),
          if (section.audio)
            SwitchListTile(
              contentPadding: EdgeInsets.zero,
              value: _audioInputEnabled,
              onChanged: _busy ? null : (v) => setState(() => _audioInputEnabled = v),
              title: const Text('Microphone input enabled'),
            ),
          Align(
            alignment: Alignment.centerRight,
            child: FilledButton(
              onPressed: _busy ? null : () => _save(section),
              child: Text(section.saveLabel),
            ),
          ),
        ],
      ),
    ),
  );

  @override
  Widget build(BuildContext context) {
    final empty = _sections.every((section) => section.saved == null);
    return Scaffold(
      appBar: AppBar(title: const Text('Audio & LLM')),
      body: _busy && empty
          ? const Center(child: CircularProgressIndicator())
          : ListView(
              padding: const EdgeInsets.all(16),
              children: [
                if (_error != null && empty)
                  Padding(
                    padding: const EdgeInsets.only(bottom: 12),
                    child: FilledButton.tonal(
                      onPressed: _load,
                      child: const Text('Retry'),
                    ),
                  ),
                for (final section in _sections) ...[
                  if (section != _sections.first) const SizedBox(height: 12),
                  _card(section),
                ],
                if (_error != null)
                  Padding(
                    padding: const EdgeInsets.only(top: 8),
                    child: Text(_error!, style: TextStyle(color: Theme.of(context).colorScheme.error)),
                  ),
                if (_status != null)
                  Padding(padding: const EdgeInsets.only(top: 8), child: Text(_status!)),
              ],
            ),
    );
  }
}
