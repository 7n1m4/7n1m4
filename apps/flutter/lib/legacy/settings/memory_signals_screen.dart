// SPDX-License-Identifier: MIT

import 'dart:async';

import 'package:material_ui/material_ui.dart';
import 'package:flutter/services.dart';

import '../../connection/connection_error.dart';
import '../../daemon_client/daemon_client.dart';
import 'card_preferences.dart';

/// Console for the six `extensions.airi.dreamState` fields of the active card.
/// Mirrors the deleted `packages/stage-pages/src/pages/settings/modules/memory-signals.vue`
/// (web-death C1, `c331e8ed`): every control writes straight through to
/// `cards.update` with a whole-document spread, so sibling keys survive the patch.
class MemorySignalsScreen extends StatefulWidget {
  const MemorySignalsScreen({super.key, required this.client});

  final DaemonClient client;

  @override
  State<MemorySignalsScreen> createState() => _MemorySignalsScreenState();
}

class _MemorySignalsScreenState extends State<MemorySignalsScreen> {
  final TextEditingController _maxSessions = TextEditingController();
  final TextEditingController _timeout = TextEditingController();
  final TextEditingController _minTurns = TextEditingController();

  Map<String, dynamic>? _card;
  String? _cardId;
  bool _busy = true;
  String? _error;
  String? _status;
  String? _syncWarning;
  // `mounted` is still true while dispose() runs, so a flushed save needs an
  // explicit flag to skip setState on an element that is being unmounted.
  bool _disposing = false;
  // One timer per field: typing in two numeric fields inside the same window
  // must not cancel the first field's pending save.
  final _pendingNumeric = <String, ({Timer timer, VoidCallback save})>{};

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void dispose() {
    _disposing = true;
    for (final pending in _pendingNumeric.values) {
      pending.timer.cancel();
      pending.save();
    }
    _pendingNumeric.clear();
    _maxSessions.dispose();
    _timeout.dispose();
    _minTurns.dispose();
    super.dispose();
  }

  Future<void> _load() async {
    try {
      final (:id, :card) = await loadCardPreferences(widget.client);
      if (!mounted) return;
      _cardId = id;
      _card = card;
      _syncControllers(card);
    } on Object catch (e) {
      if (!mounted) return;
      _error = userSafeConnectionError(e, context: 'dream-state.load');
    }
    setState(() => _busy = false);
  }

  void _syncControllers(Map<String, dynamic>? card) {
    final dreamState = _dreamStateFrom(card);
    _maxSessions.text = _numberText(dreamState['maxSessionsPerDay'], 4);
    _timeout.text = _numberText(dreamState['sessionTimeoutMinutes'], 60);
    _minTurns.text = _numberText(dreamState['minConversationTurns'], 4);
  }

  void _setUiState(void Function() update) {
    if (mounted && !_disposing) setState(update);
  }

  Future<void> _patchDreamState(Map<String, dynamic> patch) async {
    final card = _card;
    final cardId = _cardId;
    if (card == null || cardId == null || cardId.isEmpty) return;

    _setUiState(() {
      _busy = true;
      _error = null;
      _status = null;
      _syncWarning = null;
    });
    try {
      final updated = await saveCardPreferences(widget.client, cardId, card, (
        airi,
      ) {
        airi['dreamState'] = <String, dynamic>{
          ...cardFields(airi['dreamState']),
          ...patch,
        };
      });
      // The save succeeded: commit locally before the best-effort refresh. A
      // failed refresh is only a sync warning, never a save error.
      if (_disposing || !mounted) return;
      _setUiState(() {
        _card = updated;
        _syncControllers(updated);
        _status = 'Dream state updated.';
      });
      await _refreshSaved(cardId, updated);
    } on Object catch (e) {
      _setUiState(
        () => _error = userSafeConnectionError(e, context: 'dream-state.save'),
      );
    } finally {
      _setUiState(() => _busy = false);
    }
  }

  /// Best-effort read-back of a successful save. Only the warning changes on
  /// failure: the committed values stay visible and editable.
  Future<void> _refreshSaved(
    String cardId,
    Map<String, dynamic> savedDocument,
  ) async {
    _setUiState(() => _syncWarning = null);
    try {
      final saved = await widget.client.cardsGet(cardId);
      _setUiState(() {
        _card = saved ?? savedDocument;
        _syncControllers(_card);
      });
    } on Object {
      _setUiState(
        () => _syncWarning = 'Saved, but could not refresh latest settings',
      );
    }
  }

  static Map<String, dynamic> _dreamStateFrom(Map<String, dynamic>? card) {
    final extensions = cardFields(card?['extensions']);
    final airi = cardFields(extensions['airi']);
    return cardFields(airi['dreamState']);
  }

  static String _numberText(Object? value, int fallback) {
    if (value is num && value.isFinite && value.toInt() != 0) {
      return value.toInt().toString();
    }
    return fallback.toString();
  }

  static String _threshold(Object? value) => switch (value) {
    'minimal' => 'minimal',
    'lush' => 'lush',
    _ => 'balanced',
  };

  @override
  Widget build(BuildContext context) {
    final dreamState = _dreamStateFrom(_card);
    final threshold = _threshold(dreamState['journalingThreshold']);

    return Scaffold(
      appBar: AppBar(title: const Text('The Dream State')),
      body: _busy && _card == null
          ? const Center(child: CircularProgressIndicator())
          : ListView(
              padding: const EdgeInsets.all(16),
              children: <Widget>[
                if (_error != null)
                  Padding(
                    padding: const EdgeInsets.only(bottom: 8),
                    child: Text(
                      _error!,
                      key: const Key('dream-save-error'),
                      style: TextStyle(
                        color: Theme.of(context).colorScheme.error,
                      ),
                    ),
                  ),
                if (_status != null)
                  Padding(
                    padding: const EdgeInsets.only(bottom: 8),
                    child: Text(_status!, key: const Key('dream-save-status')),
                  ),
                if (_syncWarning != null)
                  Padding(
                    padding: const EdgeInsets.only(bottom: 8),
                    child: Row(
                      children: <Widget>[
                        Expanded(
                          child: Text(
                            _syncWarning!,
                            key: const Key('dream-sync-warning'),
                          ),
                        ),
                        TextButton(
                          onPressed: () {
                            final id = _cardId;
                            final card = _card;
                            if (id != null && card != null) {
                              _refreshSaved(id, card);
                            }
                          },
                          child: const Text('Retry'),
                        ),
                      ],
                    ),
                  ),
                if (_card == null)
                  ListTile(
                    title: Text(
                      _cardId == null
                          ? 'No active card selected.'
                          : 'Card not found.',
                    ),
                  )
                else ...<Widget>[
                  SwitchListTile(
                    key: const Key('dream-state-enabled'),
                    title: const Text('Enable Dream State'),
                    subtitle: const Text(
                      'Allow idle-time chips generation for the active character',
                    ),
                    value: dreamState['enabled'] == true,
                    onChanged: _busy
                        ? null
                        : (value) => _patchDreamState(<String, dynamic>{
                            'enabled': value,
                          }),
                  ),
                  const SizedBox(height: 8),
                  const Text(
                    'Journaling Threshold',
                    style: TextStyle(fontWeight: FontWeight.bold),
                  ),
                  DropdownButtonFormField<String>(
                    key: ValueKey<String>(
                      'dream-journaling-threshold-$threshold',
                    ),
                    initialValue: threshold,
                    decoration: const InputDecoration(
                      labelText: 'Density of recorded memories',
                    ),
                    items: const <DropdownMenuItem<String>>[
                      DropdownMenuItem<String>(
                        value: 'minimal',
                        child: Text('Minimal — tags only'),
                      ),
                      DropdownMenuItem<String>(
                        value: 'balanced',
                        child: Text('Balanced — significant moments'),
                      ),
                      DropdownMenuItem<String>(
                        value: 'lush',
                        child: Text('Lush — most sessions'),
                      ),
                    ],
                    onChanged: _busy
                        ? null
                        : (value) {
                            if (value != null) {
                              _patchDreamState(<String, dynamic>{
                                'journalingThreshold': value,
                              });
                            }
                          },
                  ),
                  const SizedBox(height: 16),
                  _numberField(
                    key: const Key('dream-max-sessions'),
                    label: 'Max Sessions / Day',
                    controller: _maxSessions,
                    fallback: 4,
                    max: 24,
                    field: 'maxSessionsPerDay',
                  ),
                  _numberField(
                    key: const Key('dream-timeout'),
                    label: 'Timeout (Minutes)',
                    controller: _timeout,
                    fallback: 60,
                    max: 1440,
                    field: 'sessionTimeoutMinutes',
                  ),
                  _numberField(
                    key: const Key('dream-min-turns'),
                    label: 'Min Turns to Dream',
                    controller: _minTurns,
                    fallback: 4,
                    max: 100,
                    field: 'minConversationTurns',
                  ),
                  SwitchListTile(
                    key: const Key('dream-strict-afk'),
                    title: const Text('Strict AFK Gating'),
                    subtitle: const Text("Only dreams while you're away"),
                    value: dreamState['strictAfkGating'] != false,
                    onChanged: _busy
                        ? null
                        : (value) => _patchDreamState(<String, dynamic>{
                            'strictAfkGating': value,
                          }),
                  ),
                ],
              ],
            ),
    );
  }

  Widget _numberField({
    required Key key,
    required String label,
    required TextEditingController controller,
    required int fallback,
    required int max,
    required String field,
  }) {
    void edit(String text, {bool submit = false}) {
      _pendingNumeric.remove(field)?.timer.cancel();
      // Capture the value before a sibling save can refresh this controller.
      final parsed = int.tryParse(text.trim());
      final value = parsed == null || parsed == 0
          ? fallback
          : parsed.clamp(1, max).toInt();
      void save() => _patchDreamState(<String, dynamic>{field: value});
      if (submit) {
        save();
        return;
      }
      final timer = Timer(const Duration(milliseconds: 150), () {
        _pendingNumeric.remove(field);
        save();
      });
      _pendingNumeric[field] = (timer: timer, save: save);
    }

    return Padding(
      padding: const EdgeInsets.only(bottom: 12),
      child: TextFormField(
        key: key,
        controller: controller,
        enabled: !_busy,
        keyboardType: TextInputType.number,
        inputFormatters: <TextInputFormatter>[
          FilteringTextInputFormatter.digitsOnly,
        ],
        decoration: InputDecoration(labelText: label),
        onChanged: _busy ? null : edit,
        onFieldSubmitted: _busy ? null : (text) => edit(text, submit: true),
      ),
    );
  }
}
