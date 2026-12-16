// SPDX-License-Identifier: MIT

// Native adaptation of dasilva333/airi's MIT llm-marker-parser.ts and queues.ts.
// Tokenization observes actor identity; only ordered playback dispatch performs
// visible actions. Never dispatch both these tokens and the same raw turn.
import 'dart:async';
import 'dart:convert';

sealed class ActStreamToken {
  const ActStreamToken();
}

final class ActLiteralText extends ActStreamToken {
  const ActLiteralText(this.text);
  final String text;
}

final class ActCueCommand extends ActStreamToken {
  const ActCueCommand({
    required this.kind,
    required this.tag,
    this.actorId = 'default',
    this.intensity = 0.7,
    this.durationMs,
  });
  final String kind;
  final String tag;
  final String actorId;
  final double intensity;
  final int? durationMs;
}

final class ActDelayCommand extends ActStreamToken {
  const ActDelayCommand(this.duration);
  final Duration duration;
}

final class ActActorSwitch extends ActStreamToken {
  const ActActorSwitch(this.actorId);
  final String actorId;
}

final class ActStickerCommand extends ActStreamToken {
  const ActStickerCommand({
    required this.id,
    this.surface = 'chat',
    this.weight = 0.5,
    this.pos = 'random',
  });
  final String id;
  final String surface;
  final double weight;
  final String pos;
}

const _canonicalEmotions = {
  'happy', 'sad', 'angry', 'surprised', 'think', 'awkward',
  'question', 'curious', 'neutral', 'cool',
};
final _safeTag = RegExp(r'^[a-zA-Z0-9_-]{1,32}$');
final _attributes = RegExp(
  r'''([a-zA-Z_]\w*)\s*[:=]\s*(?:"([^"]*)"|'([^']*)'|([^\s,]+))''',
);
final _header = RegExp(r'^(ACTOR|ACT|DELAY|STICKER)(?::|\s+)([\s\S]*)$', caseSensitive: false);

/// A bounded streaming/turn tokenizer. Buffers only a delimiter candidate, an
/// incomplete marker (at most 1024 UTF-16 units), and a trailing high surrogate.
/// Malformed/unknown and unfinished final markers are not fed to speech.
class ActMarkerTokenizer {
  static const _escapedOpen = "<{'|'}";
  static const _escapedClose = "{'|'}>";
  static const _maxMarkerLength = 1024;

  final _marker = StringBuffer();
  String _delimiter = '';
  String _surrogate = '';
  String _actorId = 'default';
  bool _angle = false;
  bool _inMarker = false;
  bool _dropping = false;
  bool _lastPipe = false;
  int? _quote;
  bool _escaped = false;

  List<ActStreamToken> feed(String delta, {bool isFinal = false}) {
    var input = _surrogate.isEmpty ? delta : _surrogate + delta;
    _surrogate = '';
    if (!isFinal && input.isNotEmpty) {
      final last = input.codeUnitAt(input.length - 1);
      if (last >= 0xd800 && last <= 0xdbff) {
        _surrogate = input.substring(input.length - 1);
        input = input.substring(0, input.length - 1);
      }
    }
    final tokens = <ActStreamToken>[];
    final literal = StringBuffer();
    for (final unit in input.codeUnits) {
      _normalize(unit, literal, tokens);
    }
    if (isFinal) {
      // Flush a non-matching escaped-delimiter prefix before ending the turn.
      for (final unit in _delimiter.codeUnits) {
        _accept(unit, literal, tokens);
      }
      if (_angle) literal.write('<');
      reset();
    }
    if (literal.isNotEmpty) tokens.add(ActLiteralText(literal.toString()));
    return tokens;
  }

  List<ActStreamToken> finish() => feed('', isFinal: true);

  void reset() {
    _marker.clear();
    _delimiter = '';
    _surrogate = '';
    _actorId = 'default';
    _angle = false;
    _inMarker = false;
    _dropping = false;
    _lastPipe = false;
    _quote = null;
    _escaped = false;
  }

  void _normalize(int unit, StringBuffer literal, List<ActStreamToken> tokens) {
    if (_delimiter.isEmpty && unit != 60 && unit != 123) {
      _accept(unit, literal, tokens);
      return;
    }
    _delimiter += String.fromCharCode(unit);
    while (_delimiter.isNotEmpty) {
      if (_delimiter == _escapedOpen || _delimiter == _escapedClose) {
        final normalized = _delimiter == _escapedOpen ? '<|' : '|>';
        _delimiter = '';
        for (final unit in normalized.codeUnits) {
          _accept(unit, literal, tokens);
        }
      } else if (_escapedOpen.startsWith(_delimiter) || _escapedClose.startsWith(_delimiter)) {
        break;
      } else {
        _accept(_delimiter.codeUnitAt(0), literal, tokens);
        _delimiter = _delimiter.substring(1);
      }
    }
  }

  void _accept(int unit, StringBuffer literal, List<ActStreamToken> tokens) {
    if (!_inMarker) {
      if (_angle) {
        _angle = false;
        if (unit == 124) {
          if (literal.isNotEmpty) {
            tokens.add(ActLiteralText(literal.toString()));
            literal.clear();
          }
          _inMarker = true;
          return;
        }
        literal.write('<');
      }
      if (unit == 60) {
        _angle = true;
      } else {
        literal.writeCharCode(unit);
      }
      return;
    }
    if (_quote == null && (unit == 62 || (unit == 125 && _lastPipe))) {
      if (!_dropping) {
        final marker = _marker.toString();
        _parse(_lastPipe ? marker.substring(0, marker.length - 1) : marker, tokens);
      }
      _marker.clear();
      _inMarker = false;
      _dropping = false;
      _lastPipe = false;
      return;
    }
    if (_escaped) {
      _escaped = false;
    } else if (_quote != null) {
      if (unit == 92) {
        _escaped = true;
      } else if (unit == _quote) {
        _quote = null;
      }
    } else if (unit == 34 || unit == 39) {
      _quote = unit;
    }
    _lastPipe = unit == 124;
    if (!_dropping) {
      if (_marker.length >= _maxMarkerLength) {
        _marker.clear();
        _dropping = true;
      } else {
        _marker.writeCharCode(unit);
      }
    }
  }

  void _parse(String marker, List<ActStreamToken> tokens) {
    final match = _header.firstMatch(marker);
    if (match == null) return;
    final body = match[2]!.trim();
    switch (match[1]!.toUpperCase()) {
      case 'ACTOR':
        if (_safeTag.hasMatch(body)) {
          _actorId = body;
          tokens.add(ActActorSwitch(body));
        }
      case 'DELAY':
        final value = _number(body);
        if (value != null) {
          final ms = value <= 0 ? 0 : (value < 50 ? value * 1000 : value).clamp(0, 10000).round();
          tokens.add(ActDelayCommand(Duration(milliseconds: ms)));
        }
      case 'ACT':
        _parseCues(body, tokens);
      case 'STICKER':
        final json = _jsonObject(body);
        final fields = json ?? <String, dynamic>{
          for (final (key, value) in _shortFields(body)) key: value,
        };
        final id = fields['id'] ?? (fields.isEmpty ? body : null);
        if (id is! String || !_safeTag.hasMatch(id)) return;
        final surface = fields['surface'];
        final pos = fields['pos'];
        tokens.add(ActStickerCommand(
          id: id,
          surface: const {'chat', 'stage', 'both'}.contains(surface) ? surface as String : 'chat',
          weight: (_number(fields['weight']) ?? .5).clamp(.1, 1.0),
          pos: const {'topLeft', 'topRight', 'bottomLeft', 'bottomRight', 'random', 'center'}.contains(pos) ? pos as String : 'random',
        ));
    }
  }

  void _parseCues(String body, List<ActStreamToken> tokens) {
    final object = _jsonObject(body);
    final seen = <(String, String)>{};
    if (object != null) {
      final rawActor = object['actor'];
      final actor = rawActor is String && _safeTag.hasMatch(rawActor) ? rawActor.toLowerCase() : _actorId;
      for (final key in ['emotion', 'motion', 'vfx', 'aura']) {
        final value = object[key];
        final details = value is Map ? value : const <String, dynamic>{};
        final name = value is String ? value : details['name'];
        if (name is! String || !_safeTag.hasMatch(name)) continue;
        final kind = key == 'aura' ? 'vfx' : key;
        final lower = name.toLowerCase();
        final tag = kind == 'emotion' && _canonicalEmotions.contains(lower) ? lower : name;
        if (!seen.add((kind, tag))) continue;
        tokens.add(ActCueCommand(
          kind: kind, tag: tag, actorId: actor,
          intensity: (_number(details['intensity']) ?? 1).clamp(0.0, 1.0),
          durationMs: _duration(details) ?? _duration(object),
        ));
      }
      return;
    }
    if (body.startsWith('{') || body.startsWith('[') || body.startsWith('"')) return;
    final fields = _shortFields(body).toList();
    final options = <String, dynamic>{for (final (key, value) in fields) key: value};
    final rawActor = options['actor'];
    final actor = rawActor is String && _safeTag.hasMatch(rawActor) ? rawActor.toLowerCase() : _actorId;
    for (final (key, name) in fields) {
      if (!const {'emotion', 'motion', 'vfx', 'aura'}.contains(key) || !_safeTag.hasMatch(name)) continue;
      final kind = key == 'aura' ? 'vfx' : key;
      final tag = name.toLowerCase();
      if (!seen.add((kind, tag))) continue;
      tokens.add(ActCueCommand(
        kind: kind, tag: tag, actorId: actor,
        intensity: (_number(options['intensity']) ?? .7).clamp(0.0, 1.0),
        durationMs: _duration(options),
      ));
    }
  }
}

Iterable<(String, String)> _shortFields(String body) sync* {
  for (final match in _attributes.allMatches(body)) {
    yield (match[1]!.toLowerCase(), match[2] ?? match[3] ?? match[4]!);
  }
}

Map<String, dynamic>? _jsonObject(String body) {
  for (final candidate in [body, '{$body}']) {
    try {
      final object = jsonDecode(candidate);
      if (object is Map<String, dynamic>) return object;
    } on FormatException {
      // A short-form marker is not JSON. Try the brace-wrapped form next.
    }
  }
  return null;
}

double? _number(Object? value) {
  final number = value is num ? value.toDouble() : value is String ? double.tryParse(value) : null;
  return number != null && number.isFinite ? number : null;
}

int? _duration(Map<dynamic, dynamic> fields) {
  final ms = _number(fields['duration_ms']);
  if (ms != null && ms >= 0) return ms.clamp(0, 60000).round();
  final seconds = _number(fields['duration']);
  return seconds != null && seconds >= 0 && seconds <= 60 ? (seconds * 1000).round() : null;
}

/// FIFO playback-boundary dispatch, including across concurrent [dispatch]
/// calls. Await [onText] for real audio completion before advancing actions.
/// [cancel] invalidates every queued batch and releases a pending delay/callback;
/// stopping a device already playing remains the playback owner's responsibility.
class ActActionDispatcher {
  ActActionDispatcher({this.onText, this.onCue, this.onActor, this.onSticker, this.delay});

  final FutureOr<void> Function(ActLiteralText)? onText;
  final FutureOr<void> Function(ActCueCommand)? onCue;
  final FutureOr<void> Function(ActActorSwitch)? onActor;
  final FutureOr<void> Function(ActStickerCommand)? onSticker;
  final Future<void> Function(Duration)? delay;
  Future<void> _tail = Future<void>.value();
  Completer<void> _cancelled = Completer<void>();
  int _generation = 0;

  Future<void> dispatch(Iterable<ActStreamToken> tokens) {
    final generation = _generation;
    final cancelled = _cancelled.future;
    final result = _tail.then((_) async {
      for (final token in tokens) {
        if (generation != _generation) return;
        final FutureOr<void> Function()? action = switch (token) {
          ActLiteralText() => onText == null ? null : () => onText!(token),
          ActCueCommand() => onCue == null ? null : () => onCue!(token),
          ActActorSwitch() => onActor == null ? null : () => onActor!(token),
          ActStickerCommand() => onSticker == null ? null : () => onSticker!(token),
          ActDelayCommand() => () => _wait(token.duration, cancelled),
        };
        if (action != null) {
          await Future.any<void>([Future<void>.sync(action), cancelled]);
        }
      }
    });
    // Preserve the caller's failure, but do not poison subsequent batches.
    _tail = result.then<void>((_) {}, onError: (Object error, StackTrace stack) {});
    return result;
  }

  Future<void> _wait(Duration duration, Future<void> cancelled) async {
    final wait = delay;
    if (wait != null) {
      await wait(duration);
    } else {
      final done = Completer<void>();
      final timer = Timer(duration, done.complete);
      try {
        await Future.any<void>([done.future, cancelled]);
      } finally {
        timer.cancel();
      }
    }
  }

  void cancel() {
    _generation++;
    _cancelled.complete();
    _cancelled = Completer<void>();
  }
}
