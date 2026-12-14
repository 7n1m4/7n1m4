// SPDX-License-Identifier: GPL-3.0-or-later

import 'dart:convert';

import 'package:flutter/material.dart';

import '../../connection/connection_error.dart';
import '../../daemon_client/daemon_client.dart';

const int _maxContextBytes = 8 * 1024;

/// Bound [text] to [_maxContextBytes] UTF-8 bytes, dropping whole leading
/// code units so the tail (most recent turns) survives the cut.
String boundedDatingContext(String text) {
  if (utf8.encode(text).length <= _maxContextBytes) return text;
  var start = 0;
  var tail = text;
  while (start < text.length && utf8.encode(tail).length > _maxContextBytes) {
    start += 1;
    tail = text.substring(start);
  }
  return tail;
}

double? _asFiniteDouble(Object? v) =>
    v is num && v.isFinite ? v.toDouble() : null;

/// Contained dating-sim screen. The daemon owns narrative generation and
/// state; this widget only renders the current subtitle/choices, appends the
/// tapped choice to the local transcript, asks the daemon for the next turn,
/// and persists the transcript back fail-soft. No invented choices and no
/// local LLM calls: an error reply shows as unavailable, never as content.
class DatingScreen extends StatefulWidget {
  const DatingScreen({super.key, required this.client});

  final DaemonClient client;

  @override
  State<DatingScreen> createState() => _DatingScreenState();
}

class _DatingScreenState extends State<DatingScreen> {
  bool _loading = true;
  bool _busy = false;
  String? _unavailable;
  String? _characterId;
  String? _universeId;
  double? _mood;
  double? _intimacy;
  final List<String> _transcript = <String>[];
  String _subtitle = '';
  List<String> _choices = const <String>[];

  @override
  void initState() {
    super.initState();
    _load();
  }

  Future<void> _load() async {
    String? characterId;
    String? universeId;
    double? mood;
    double? intimacy;
    final transcript = <String>[];
    try {
      final raw = await widget.client.datingSimGet(_characterId ?? '');
      if (raw.isNotEmpty) {
        final decoded = jsonDecode(raw);
        if (decoded is Map<String, dynamic>) {
          final cid = decoded['characterId'];
          if (cid is String && cid.isNotEmpty) characterId = cid;
          final uid = decoded['universeId'];
          if (uid is String && uid.isNotEmpty) universeId = uid;
          mood = _asFiniteDouble(decoded['mood']);
          intimacy = _asFiniteDouble(decoded['intimacy']);
          final t = decoded['transcript'];
          if (t is List) {
            for (final e in t) {
              if (e is String && e.isNotEmpty) transcript.add(e);
            }
          }
          final sub = decoded['subtitle'];
          if (sub is String) _subtitle = sub;
          final ch = decoded['choices'];
          if (ch is List) {
            _choices = ch.whereType<String>().toList(growable: false);
          }
        } else if (decoded is String && decoded.isNotEmpty) {
          transcript.add(decoded);
        }
      }
    } on Object {
      // Fail-soft: an unreadable state renders as an empty transcript.
    }
    if (!mounted) return;
    setState(() {
      _characterId = characterId;
      _universeId = universeId;
      _mood = mood;
      _intimacy = intimacy;
      _transcript
        ..clear()
        ..addAll(transcript);
      _loading = false;
    });
  }

  String get _context => boundedDatingContext(_transcript.join('\n'));

  Future<void> _persist() async {
    try {
      await widget.client.datingSimSet(
        _characterId ?? '',
        jsonEncode(<String, dynamic>{
          if (_characterId != null) 'characterId': _characterId,
          if (_universeId != null) 'universeId': _universeId,
          'transcript': _transcript,
          'subtitle': _subtitle,
          'choices': _choices,
          if (_mood != null) 'mood': _mood,
          if (_intimacy != null) 'intimacy': _intimacy,
        }),
      );
    } on Object {
      // Fail-soft: a failed persist never blocks the turn already rendered.
    }
  }

  Future<void> _choose(String choice) async {
    if (_busy) return;
    setState(() {
      _busy = true;
      _unavailable = null;
      _transcript.add(choice);
    });
    try {
      final next = await widget.client.datingSimGenerateNarrative(
        characterId: _characterId,
        universeId: _universeId,
        context: _context,
        mood: _mood,
        intimacy: _intimacy,
      );
      if (!mounted) return;
      setState(() {
        _subtitle = next.subtitle;
        _choices = next.choices;
        _transcript.add(next.subtitle);
      });
    } on Object catch (e) {
      if (!mounted) return;
      setState(
        () => _unavailable = userSafeConnectionError(
          e,
          context: 'dating_sim.generate_narrative:',
        ),
      );
    } finally {
      if (mounted) setState(() => _busy = false);
    }
    await _persist();
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(title: const Text('Dating sim')),
      body: ListView(
        padding: const EdgeInsets.all(16),
        children: <Widget>[
          if (_loading) ...<Widget>[
            const Center(child: CircularProgressIndicator()),
            const SizedBox(height: 12),
            const Text('Loading dating sim state...'),
          ] else if (_transcript.isEmpty && _subtitle.isEmpty) ...<Widget>[
            const Text('No dating sim transcript yet.'),
            const SizedBox(height: 8),
            const Text('Start a scene from chat to begin here.'),
          ] else ...<Widget>[
            for (final line in _transcript)
              Padding(
                padding: const EdgeInsets.only(bottom: 8),
                child: Text(line),
              ),
            if (_subtitle.isNotEmpty &&
                !_transcript.contains(_subtitle)) ...<Widget>[
              const SizedBox(height: 4),
              Text(_subtitle, style: Theme.of(context).textTheme.titleSmall),
            ],
          ],
          if (_unavailable != null) ...<Widget>[
            const SizedBox(height: 12),
            Text(
              'Narrative unavailable: $_unavailable',
              style: TextStyle(color: Theme.of(context).colorScheme.error),
            ),
          ],
          if (_busy) ...<Widget>[
            const SizedBox(height: 12),
            const Center(child: CircularProgressIndicator()),
          ] else if (_choices.isNotEmpty && _unavailable == null) ...<Widget>[
            const SizedBox(height: 16),
            for (final choice in _choices)
              Padding(
                padding: const EdgeInsets.only(bottom: 8),
                child: FilledButton(
                  onPressed: () => _choose(choice),
                  child: Text(choice),
                ),
              ),
          ],
        ],
      ),
    );
  }
}
