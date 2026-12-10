// SPDX-License-Identifier: GPL-3.0-or-later

import 'dart:async';

import 'package:flutter/material.dart';

import '../../connection/connection_error.dart';
import '../../daemon_client/daemon_client.dart';

/// One canonical emotion slot from the Vue Emotion Calibration Studio
/// (`CANONICAL_EMOTIONS` in `EmotionCalibrationStudio.vue`).
typedef _EmotionSlot = ({String id, String label, String emoji, String hint});

const List<_EmotionSlot> _emotionSlots = <_EmotionSlot>[
  (id: 'smile', label: 'Smile', emoji: '😊', hint: 'e.g. Fun, Joy, exp_01'),
  (id: 'blush', label: 'Blush', emoji: '😳', hint: 'e.g. Joy, exp_02'),
  (id: 'pout', label: 'Pout', emoji: '😠', hint: 'e.g. Angry, exp_03'),
  (
    id: 'surprise',
    label: 'Surprise',
    emoji: '😲',
    hint: 'e.g. Surprised, exp_04',
  ),
  (id: 'wink', label: 'Wink', emoji: '😉', hint: 'e.g. Blink_L, exp_05'),
  (id: 'shy', label: 'Shy', emoji: '🙈', hint: 'e.g. Sorrow, exp_06'),
];

/// Built-in semantic maps for the bundled starter models, mirrored from
/// `BUILTIN_MODEL_PRESETS` in the Vue studio. Unknown model ids get none.
const Map<String, Map<String, String>> _builtinPresets =
    <String, Map<String, String>>{
      'preset-vrm-1': <String, String>{
        'smile': 'Fun',
        'blush': 'Joy',
        'pout': 'Angry',
        'surprise': 'Surprised',
        'wink': 'Blink_L',
        'shy': 'Sorrow',
      },
      'preset-vrm-2': <String, String>{
        'smile': 'Fun',
        'blush': 'Joy',
        'pout': 'Angry',
        'surprise': 'Surprised',
        'wink': 'Blink_L',
        'shy': 'Sorrow',
      },
      'preset-live2d-1': <String, String>{
        'smile': 'exp_01',
        'blush': 'exp_02',
        'pout': 'exp_03',
        'surprise': 'exp_04',
        'wink': 'exp_05',
        'shy': 'exp_06',
      },
      'preset-live2d-2': <String, String>{
        'smile': 'exp_01',
        'blush': 'exp_02',
        'pout': 'exp_03',
        'surprise': 'exp_04',
        'wink': 'exp_05',
        'shy': 'exp_06',
      },
    };

/// Emotion calibration for the active card: maps the six canonical slots to
/// the model's own expression/motion names and edits the acting directives
/// prompt. Mirrors `settings/models/emotions.vue`: the save re-reads the
/// card, spreads the whole document, and replaces only the `acting` keys it
/// owns, so sibling keys survive. Fails closed with no active card.
class EmotionCalibrationScreen extends StatefulWidget {
  const EmotionCalibrationScreen({super.key, required this.client});

  final DaemonClient client;

  @override
  State<EmotionCalibrationScreen> createState() =>
      _EmotionCalibrationScreenState();
}

class _EmotionCalibrationScreenState extends State<EmotionCalibrationScreen> {
  static const String _cardsSettingsSection = 'cards';
  static const String _fallbackModelId = 'preset-live2d-2';

  final Map<String, TextEditingController> _slotControllers =
      <String, TextEditingController>{
        for (final slot in _emotionSlots) slot.id: TextEditingController(),
      };
  final TextEditingController _directives = TextEditingController();
  final TextEditingController _modelId = TextEditingController();

  Map<String, dynamic>? _card;
  String? _cardId;
  String _resolvedModelId = '';
  bool _editingModel = false;
  int _generation = 0;
  bool _busy = false;
  bool _loaded = false;
  String? _error;
  String? _status;

  @override
  void initState() {
    super.initState();
    unawaited(_load());
  }

  @override
  void dispose() {
    for (final controller in _slotControllers.values) {
      controller.dispose();
    }
    _directives.dispose();
    _modelId.dispose();
    super.dispose();
  }

  static Map<String, dynamic>? _airiOf(Map<String, dynamic>? card) {
    final extensions = card?['extensions'];
    if (extensions is! Map) return null;
    final airi = extensions['airi'];
    if (airi is! Map) return null;
    return Map<String, dynamic>.from(airi);
  }

  /// The card's display-model id, in the same precedence the stage uses:
  /// `active_state`, then `modules`, then top-level. Null when the card
  /// carries none.
  static String? _displayModelIdOf(Map<String, dynamic>? card) {
    final airi = _airiOf(card);
    if (airi == null) return null;
    final candidates = <Object?>[
      airi['active_state'] is Map
          ? (airi['active_state'] as Map)['displayModelId']
          : null,
      airi['modules'] is Map
          ? (airi['modules'] as Map)['displayModelId']
          : null,
      airi['displayModelId'],
    ];
    for (final candidate in candidates) {
      if (candidate is String && candidate.trim().isNotEmpty) {
        return candidate;
      }
    }
    return null;
  }

  Future<void> _load() async {
    final generation = ++_generation;
    setState(() {
      _busy = true;
      _error = null;
      _status = null;
    });
    try {
      final settings = await widget.client.settingsGet(_cardsSettingsSection);
      final rawId = settings['activeCardId'] ?? settings['active_card_id'];
      final cardId = rawId is String && rawId.isNotEmpty ? rawId : null;
      final card = cardId == null ? null : await widget.client.cardsGet(cardId);
      if (!mounted || generation != _generation) return;
      final modelId = _displayModelIdOf(card) ?? _fallbackModelId;
      setState(() {
        _cardId = cardId;
        _card = card;
        _resolvedModelId = modelId;
        _seedControllers(card, modelId);
        _loaded = true;
      });
    } on Object catch (e) {
      if (!mounted || generation != _generation) return;
      setState(() {
        _loaded = true;
        _error = userSafeConnectionError(
          e,
          context: 'emotion-calibration.load',
        );
      });
    } finally {
      if (mounted && generation == _generation) {
        setState(() => _busy = false);
      }
    }
  }

  void _seedControllers(Map<String, dynamic>? card, String modelId) {
    final merged = <String, String>{...?_builtinPresets[modelId]};
    final airi = _airiOf(card);
    final rawMappings = airi?['emotionMappings'];
    if (rawMappings is Map) {
      for (final entry in rawMappings.entries) {
        final key = entry.key;
        final value = entry.value;
        if (key is String && value is String && value.trim().isNotEmpty) {
          merged[key] = value;
        }
      }
    }
    for (final slot in _emotionSlots) {
      _slotControllers[slot.id]!.text = merged[slot.id] ?? '';
    }
    final acting = airi?['acting'];
    final prompt = acting is Map ? acting['modelExpressionPrompt'] : null;
    _directives.text = prompt is String ? prompt : '';
    _modelId.text = modelId;
  }

  void _applyBuiltinPreset() {
    final modelId = _modelId.text.trim().isEmpty
        ? _resolvedModelId
        : _modelId.text.trim();
    final preset = _builtinPresets[modelId];
    if (preset == null) {
      setState(() => _status = 'No built-in preset for model $modelId.');
      return;
    }
    setState(() {
      for (final slot in _emotionSlots) {
        _slotControllers[slot.id]!.text = preset[slot.id] ?? '';
      }
      _status = 'Applied the built-in preset for $modelId.';
    });
  }

  Future<void> _save() async {
    final card = _card;
    final cardId = _cardId;
    final modelId = _modelId.text.trim();
    if (card == null || cardId == null || cardId.isEmpty) {
      setState(() => _error = 'No active card selected; nothing was saved.');
      return;
    }
    if (modelId.isEmpty) {
      setState(() => _error = 'Enter a display model id first.');
      return;
    }
    setState(() {
      _busy = true;
      _error = null;
      _status = null;
    });
    try {
      final fresh = await widget.client.cardsGet(cardId);
      final base = fresh ?? card;
      final extensions = base['extensions'];
      final airi = extensions is Map<String, dynamic>
          ? extensions['airi']
          : null;
      final acting = airi is Map<String, dynamic> ? airi['acting'] : null;
      final mappings = <String, String>{};
      for (final slot in _emotionSlots) {
        final value = _slotControllers[slot.id]!.text.trim();
        if (value.isNotEmpty) mappings[slot.id] = value;
      }
      final updated = <String, dynamic>{
        ...base,
        'extensions': <String, dynamic>{
          ...(extensions is Map<String, dynamic>
              ? extensions
              : const <String, dynamic>{}),
          'airi': <String, dynamic>{
            ...(airi is Map<String, dynamic>
                ? airi
                : const <String, dynamic>{}),
            'acting': <String, dynamic>{
              ...(acting is Map<String, dynamic>
                  ? acting
                  : const <String, dynamic>{}),
              'modelExpressionPrompt': _directives.text,
              'emotionMappings': mappings,
              'emotionCalibrationModelId': modelId,
            },
            'emotionMappings': mappings,
          },
        },
      };
      await widget.client.cardsUpdate(
        id: cardId,
        name: null,
        document: updated,
      );
      if (!mounted) return;
      setState(() {
        _card = updated;
        _resolvedModelId = modelId;
        _editingModel = false;
        _status = 'Emotion calibration saved.';
      });
      await _refreshSaved(cardId, updated);
    } on Object catch (e) {
      if (mounted) {
        setState(
          () => _error = userSafeConnectionError(
            e,
            context: 'emotion-calibration.save',
          ),
        );
      }
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  /// Best-effort read-back of a successful save; a failed refresh never
  /// downgrades the committed values.
  Future<void> _refreshSaved(
    String cardId,
    Map<String, dynamic> committed,
  ) async {
    try {
      final fresh = await widget.client.cardsGet(cardId);
      if (!mounted || fresh == null) return;
      setState(() => _card = fresh);
    } on Object {
      if (mounted) setState(() => _card = committed);
    }
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(title: const Text('Emotion Calibration')),
      body: _busy && !_loaded
          ? const Center(child: CircularProgressIndicator())
          : ListView(
              padding: const EdgeInsets.all(16),
              children: <Widget>[
                const Text(
                  'Connect emotional cues from dialogue to avatar facial '
                  'morphs and body motions. Each slot names the expression '
                  'or motion this model uses for that emotion.',
                ),
                if (_error != null)
                  Padding(
                    padding: const EdgeInsets.only(top: 8),
                    child: Text(
                      _error!,
                      key: const Key('emotion-calibration-error'),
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
                      key: const Key('emotion-calibration-status'),
                    ),
                  ),
                if (_card == null)
                  const ListTile(
                    title: Text('No active card selected.'),
                    subtitle: Text(
                      'Pick an active card first; calibration is saved '
                      'onto that card.',
                    ),
                  )
                else ...<Widget>[
                  const SizedBox(height: 12),
                  Row(
                    children: <Widget>[
                      Expanded(
                        child: Text(
                          'Model: ${_editingModel ? _modelId.text : _resolvedModelId}',
                          key: const Key('emotion-model-label'),
                        ),
                      ),
                      TextButton(
                        key: const Key('emotion-model-change'),
                        onPressed: _busy
                            ? null
                            : () => setState(
                                () => _editingModel = !_editingModel,
                              ),
                        child: Text(_editingModel ? 'Done' : 'Change'),
                      ),
                    ],
                  ),
                  if (_editingModel)
                    TextField(
                      key: const Key('emotion-model-id'),
                      controller: _modelId,
                      enabled: !_busy,
                      decoration: const InputDecoration(
                        labelText: 'Display model id',
                      ),
                      onChanged: (_) => setState(() {}),
                    ),
                  const SizedBox(height: 12),
                  TextField(
                    key: const Key('emotion-directives'),
                    controller: _directives,
                    enabled: !_busy,
                    minLines: 3,
                    maxLines: 6,
                    decoration: const InputDecoration(
                      labelText: 'Acting directives',
                      hintText: 'How emotions should be expressed…',
                    ),
                  ),
                  const SizedBox(height: 12),
                  Row(
                    children: <Widget>[
                      const Expanded(
                        child: Text(
                          'Emotion mappings',
                          style: TextStyle(fontWeight: FontWeight.bold),
                        ),
                      ),
                      TextButton(
                        key: const Key('emotion-apply-preset'),
                        onPressed: _busy ? null : _applyBuiltinPreset,
                        child: const Text('Apply built-in preset'),
                      ),
                    ],
                  ),
                  for (final slot in _emotionSlots)
                    Padding(
                      padding: const EdgeInsets.only(bottom: 12),
                      child: TextField(
                        key: ValueKey<String>('emotion-slot-${slot.id}'),
                        controller: _slotControllers[slot.id],
                        enabled: !_busy,
                        decoration: InputDecoration(
                          labelText: '${slot.emoji} ${slot.label}',
                          hintText: slot.hint,
                        ),
                      ),
                    ),
                  FilledButton(
                    key: const Key('emotion-calibration-save'),
                    onPressed: _busy ? null : _save,
                    child: const Text('Save calibration'),
                  ),
                  const SizedBox(height: 8),
                  Text(
                    'Saved to the active card acting settings. Other card '
                    'keys are preserved.',
                    style: Theme.of(context).textTheme.bodySmall,
                  ),
                ],
              ],
            ),
    );
  }
}
