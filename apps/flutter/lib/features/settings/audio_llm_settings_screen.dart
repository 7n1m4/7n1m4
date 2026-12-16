// SPDX-License-Identifier: MIT

import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../../connection/connection_error.dart';
import '../../daemon_client/daemon_client.dart';

/// Settings surface for daemon-owned audio device + local LLM + consciousness
/// (LLM provider) selection. All reads/writes go through `settings.get` /
/// `settings.set`; nothing is persisted locally.
class AudioLlmSettingsScreen extends StatefulWidget {
  const AudioLlmSettingsScreen({super.key, required this.client});

  final DaemonClient client;

  @override
  State<AudioLlmSettingsScreen> createState() => _AudioLlmSettingsScreenState();
}

class _AudioLlmSettingsScreenState extends State<AudioLlmSettingsScreen> {
  bool _busy = false;
  String? _error;
  String? _status;

  final Map<String, Map<String, dynamic>> _drafts = <String, Map<String, dynamic>>{};
  final Map<String, bool> _loaded = <String, bool>{};

  final TextEditingController _audioInput = TextEditingController();
  final TextEditingController _audioOutput = TextEditingController();
  bool _audioInputEnabled = true;

  final TextEditingController _llmPath = TextEditingController();
  final TextEditingController _llmContext = TextEditingController();
  final TextEditingController _llmTemp = TextEditingController();
  final TextEditingController _llmMaxTokens = TextEditingController();
  final TextEditingController _llmGpu = TextEditingController();

  final TextEditingController _consciousProvider = TextEditingController();
  final TextEditingController _consciousModel = TextEditingController();
  final TextEditingController _consciousCustom = TextEditingController();

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void dispose() {
    _audioInput.dispose();
    _audioOutput.dispose();
    _llmPath.dispose();
    _llmContext.dispose();
    _llmTemp.dispose();
    _llmMaxTokens.dispose();
    _llmGpu.dispose();
    _consciousProvider.dispose();
    _consciousModel.dispose();
    _consciousCustom.dispose();
    super.dispose();
  }

  Future<void> _load() async {
    if (!mounted) return;
    setState(() {
      _busy = true;
      _error = null;
      _status = null;
    });
    String? firstError;
    for (final section in const <String>[
      'audio-device',
      'local-llm',
      'consciousness',
    ]) {
      try {
        final values = await widget.client.settingsGet(section);
        if (!mounted) return;
        _drafts[section] = Map<String, dynamic>.from(values);
        _loaded[section] = true;
        if (section == 'audio-device') {
          _audioInput.text = (values['selectedInputDevice'] ?? '').toString();
          _audioOutput.text = (values['selectedOutputDevice'] ?? '').toString();
          _audioInputEnabled = (values['inputEnabled'] as bool?) ?? true;
        } else if (section == 'local-llm') {
          _llmPath.text = (values['modelPath'] ?? '').toString();
          _llmContext.text = (values['contextSize'] ?? '').toString();
          _llmTemp.text = (values['temperature'] ?? '').toString();
          _llmMaxTokens.text = (values['maxTokens'] ?? '').toString();
          _llmGpu.text = (values['gpuLayers'] ?? '').toString();
        } else if (section == 'consciousness') {
          _consciousProvider.text = (values['activeProvider'] ?? '').toString();
          _consciousModel.text = (values['activeModel'] ?? '').toString();
          _consciousCustom.text =
              (values['activeCustomModel'] ?? '').toString();
        }
      } on Object catch (e) {
        if (!mounted) return;
        firstError ??= e is DaemonClientException
            ? userSafeConnectionError(e, context: 'settings.load:audio-llm')
            : 'Settings could not be loaded.';
      }
    }
    if (!mounted) return;
    setState(() {
      _error = firstError;
      _busy = false;
    });
  }

  Future<void> _save(String section) async {
    final draft = _drafts[section];
    if (draft == null || _loaded[section] != true) {
      if (mounted) setState(() => _error = 'Settings not loaded yet.');
      return;
    }
    final updated = Map<String, dynamic>.from(draft);
    setState(() {
      _busy = true;
      _error = null;
      _status = null;
    });
    try {
      if (section == 'audio-device') {
        updated['selectedInputDevice'] = _audioInput.text.trim();
        updated['selectedOutputDevice'] = _audioOutput.text.trim();
        updated['inputEnabled'] = _audioInputEnabled;
      } else if (section == 'local-llm') {
        updated['modelPath'] = _llmPath.text.trim();
        String? validationError;
        final ctxText = _llmContext.text.trim();
        if (ctxText.isNotEmpty) {
          final ctx = int.tryParse(ctxText);
          if (ctx == null) {
            validationError = 'Context size must be an integer.';
          } else {
            updated['contextSize'] = ctx;
          }
        }
        final tempText = _llmTemp.text.trim();
        if (validationError == null && tempText.isNotEmpty) {
          final temp = double.tryParse(tempText);
          if (temp == null) {
            validationError = 'Temperature must be a number.';
          } else {
            updated['temperature'] = temp;
          }
        }
        final mtText = _llmMaxTokens.text.trim();
        if (validationError == null && mtText.isNotEmpty) {
          final mt = int.tryParse(mtText);
          if (mt == null) {
            validationError = 'Max tokens must be an integer.';
          } else {
            updated['maxTokens'] = mt;
          }
        }
        final gpuText = _llmGpu.text.trim();
        if (validationError == null && gpuText.isNotEmpty) {
          final gpu = int.tryParse(gpuText);
          if (gpu == null) {
            validationError = 'GPU layers must be an integer.';
          } else {
            updated['gpuLayers'] = gpu;
          }
        }
        if (validationError != null) {
          if (mounted) setState(() => _error = validationError);
          return;
        }
      } else if (section == 'consciousness') {
        updated['activeProvider'] = _consciousProvider.text.trim();
        updated['activeModel'] = _consciousModel.text.trim();
        updated['activeCustomModel'] = _consciousCustom.text.trim();
      }
      final ok = await widget.client.settingsSet(section, updated);
      if (!mounted) return;
      setState(() {
        if (ok) {
          _drafts[section] = updated;
          _status = '$section settings saved.';
        } else {
          _error = 'Could not save $section settings.';
        }
      });
    } on DaemonClientException catch (e) {
      if (mounted) {
        setState(() => _error = userSafeConnectionError(e, context: 'settings.set:$section'));
      }
    } on Object catch (e) {
      if (mounted) {
        setState(() => _error = e is DaemonClientException
            ? userSafeConnectionError(e, context: 'settings.set:$section')
            : 'Settings could not be saved.');
      }
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final enabled = !_busy;
    final initialLoading = _busy && _drafts.isEmpty;
    return Scaffold(
      appBar: AppBar(title: const Text('Audio & LLM')),
      body: initialLoading
          ? const Center(child: CircularProgressIndicator())
          : ListView(
              padding: const EdgeInsets.all(16),
              children: <Widget>[
                if (_error != null && _drafts.isEmpty)
                  Padding(
                    padding: const EdgeInsets.only(bottom: 12),
                    child: FilledButton.tonal(
                      onPressed: _busy ? null : _load,
                      child: const Text('Retry'),
                    ),
                  ),
                Card(
                  child: Padding(
                    padding: const EdgeInsets.all(12),
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: <Widget>[
                        const Text('Audio device', style: TextStyle(fontWeight: FontWeight.bold)),
                        const SizedBox(height: 8),
                        TextField(enabled: enabled, controller: _audioInput, decoration: const InputDecoration(labelText: 'Input device ID')),
                        TextField(enabled: enabled, controller: _audioOutput, decoration: const InputDecoration(labelText: 'Output device ID')),
                        SwitchListTile(contentPadding: EdgeInsets.zero, value: _audioInputEnabled, onChanged: enabled ? (v) => setState(() => _audioInputEnabled = v) : null, title: const Text('Microphone input enabled')),
                        Align(alignment: Alignment.centerRight, child: FilledButton(onPressed: enabled ? () => _save('audio-device') : null, child: const Text('Save audio device'))),
                      ],
                    ),
                  ),
                ),
                const SizedBox(height: 12),
                Card(
                  child: Padding(
                    padding: const EdgeInsets.all(12),
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: <Widget>[
                        const Text('Local LLM', style: TextStyle(fontWeight: FontWeight.bold)),
                        const SizedBox(height: 8),
                        TextField(enabled: enabled, controller: _llmPath, decoration: const InputDecoration(labelText: 'GGUF model path')),
                        TextField(enabled: enabled, controller: _llmContext, keyboardType: TextInputType.number, decoration: const InputDecoration(labelText: 'Context size')),
                        TextField(enabled: enabled, controller: _llmTemp, keyboardType: TextInputType.number, decoration: const InputDecoration(labelText: 'Temperature')),
                        TextField(enabled: enabled, controller: _llmMaxTokens, keyboardType: TextInputType.number, decoration: const InputDecoration(labelText: 'Max tokens')),
                        TextField(enabled: enabled, controller: _llmGpu, keyboardType: TextInputType.number, decoration: const InputDecoration(labelText: 'GPU layers')),
                        Align(alignment: Alignment.centerRight, child: FilledButton(onPressed: enabled ? () => _save('local-llm') : null, child: const Text('Save local LLM'))),
                      ],
                    ),
                  ),
                ),
                const SizedBox(height: 12),
                Card(
                  child: Padding(
                    padding: const EdgeInsets.all(12),
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: <Widget>[
                        const Text('Consciousness (LLM provider)', style: TextStyle(fontWeight: FontWeight.bold)),
                        const SizedBox(height: 8),
                        TextField(enabled: enabled, controller: _consciousProvider, decoration: const InputDecoration(labelText: 'Active provider ID')),
                        TextField(enabled: enabled, controller: _consciousModel, decoration: const InputDecoration(labelText: 'Active model ID')),
                        TextField(enabled: enabled, controller: _consciousCustom, decoration: const InputDecoration(labelText: 'Custom model name')),
                        Align(alignment: Alignment.centerRight, child: FilledButton(onPressed: enabled ? () => _save('consciousness') : null, child: const Text('Save consciousness'))),
                      ],
                    ),
                  ),
                ),
                if (_error != null) Padding(padding: const EdgeInsets.only(top: 8), child: Text(_error!, style: TextStyle(color: Theme.of(context).colorScheme.error))),
                if (_status != null) Padding(padding: const EdgeInsets.only(top: 8), child: Text(_status!)),
              ],
            ),
    );
  }
}
