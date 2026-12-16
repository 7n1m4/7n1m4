// SPDX-License-Identifier: MIT

/// Incremental, presentation-only sentence segmentation for local speech.
/// Control markers and fenced code never reach the speech provider, including
/// when their delimiters straddle token frames.
class TtsChunker {
  TtsChunker({int minChunkChars = 12, int maxChunkChars = 240})
      : maxChunkChars = maxChunkChars < 1 ? 1 : maxChunkChars,
        minChunkChars = minChunkChars.clamp(1, maxChunkChars < 1 ? 1 : maxChunkChars);

  final int minChunkChars;
  final int maxChunkChars;
  String _wire = '';
  String _text = '';
  String? _fence;
  bool _marker = false;

  static final _speakable = RegExp(r'[\p{L}\p{N}]', unicode: true);
  static final _space = RegExp(r'\s+');
  static final _abbreviation = RegExp(
    r'(?:\b(?:mr|mrs|ms|dr|prof|sr|jr|st|vs|etc|fig|no|inc)|\be\.g|\bi\.e|\b[A-Za-z])\.$',
    caseSensitive: false,
  );

  List<String> push(String delta) {
    _wire += delta;
    _sanitize();
    return _extract();
  }

  List<String> flush() {
    _sanitize(flushing: true);
    final chunks = _extract(flushing: true);
    reset();
    return chunks;
  }

  void reset() {
    _wire = '';
    _text = '';
    _fence = null;
    _marker = false;
  }

  void _sanitize({bool flushing = false}) {
    var i = 0;
    final prose = StringBuffer();
    while (i < _wire.length) {
      if (_marker) {
        final end = _wire.indexOf('|>', i);
        if (end < 0) {
          // Only the closing delimiter's prefix must survive a token frame.
          i = _wire.endsWith('|') && !flushing ? _wire.length - 1 : _wire.length;
          break;
        }
        _marker = false;
        i = end + 2;
        continue;
      }
      final fence = _fence;
      if (fence != null) {
        final end = _wire.indexOf(fence, i);
        if (end < 0) {
          var held = 0;
          if (!flushing) {
            while (held < 2 && _wire.length - held > i &&
                _wire[_wire.length - held - 1] == fence[0]) {
              held++;
            }
          }
          i = _wire.length - held;
          break;
        }
        _fence = null;
        i = end + 3;
        prose.write(' ');
        continue;
      }
      if (_wire.startsWith('<|', i)) {
        _marker = true;
        i += 2;
        continue;
      }
      if (_wire.startsWith('```', i) || _wire.startsWith('~~~', i)) {
        _fence = _wire.substring(i, i + 3);
        i += 3;
        prose.write(' ');
        continue;
      }
      final remaining = _wire.length - i;
      final char = _wire[i];
      if ((remaining == 1 && '<`~'.contains(char)) ||
          (remaining == 2 && (char == '`' || char == '~') && _wire[i + 1] == char)) {
        if (!flushing) break;
        // Residual delimiters are formatting, not speech.
        i = _wire.length;
        break;
      }
      prose.write(_wire[i++]);
    }
    _text += prose.toString();
    _wire = _wire.substring(i);
  }

  List<String> _extract({bool flushing = false}) {
    final chunks = <String>[];
    while (_text.isNotEmpty) {
      var end = 0;
      for (var i = 0; i < _text.length && i < maxChunkChars; i++) {
        if (!_boundary(i, flushing)) continue;
        var candidate = i + 1;
        while (candidate < _text.length && candidate < maxChunkChars &&
            '.!?。！？…"\'”’)]'.contains(_text[candidate])) {
          candidate++;
        }
        if (_text.substring(0, candidate).trim().length >= minChunkChars) {
          end = candidate;
          break;
        }
      }
      if (end == 0 && _text.length > maxChunkChars) end = _softSplit();
      if (end == 0) {
        if (!flushing) break;
        end = _text.length;
      }
      final chunk = _text.substring(0, end).replaceAll(_space, ' ').trim();
      _text = _text.substring(end).trimLeft();
      if (_speakable.hasMatch(chunk)) chunks.add(chunk);
    }
    return chunks;
  }

  bool _boundary(int i, bool flushing) {
    final char = _text[i];
    if (char == '\n') return i > 0 && _text[i - 1] == '\n';
    if (!'.!?。！？…'.contains(char)) return false;
    if (char == '.') {
      final before = _text.substring(0, i + 1);
      if (_abbreviation.hasMatch(before)) return false;
      if (i > 0 && _digit(_text.codeUnitAt(i - 1)) &&
          (i + 1 == _text.length ? !flushing : _digit(_text.codeUnitAt(i + 1)))) {
        return false;
      }
      if (i + 1 < _text.length && RegExp(r'[A-Za-z0-9]').hasMatch(_text[i + 1])) {
        return false;
      }
    }
    final start = _text.lastIndexOf(_space, i);
    final token = _text.substring(start < 0 ? 0 : start + 1, i + 1);
    if (token.contains('://') || token.startsWith('www.')) {
      // A URL's terminal period is a sentence boundary only once whitespace
      // proves it is not another domain/path component.
      return char == '.' && i + 1 < _text.length && _space.hasMatch(_text[i + 1]);
    }
    return true;
  }

  int _softSplit() {
    for (final separators in [',;、:', ' \n\t']) {
      for (var i = maxChunkChars - 1; i >= minChunkChars - 1; i--) {
        if (separators.contains(_text[i])) return i + 1;
      }
    }
    // Never cut a UTF-16 surrogate pair in half.
    final last = _text.codeUnitAt(maxChunkChars - 1);
    return maxChunkChars > 1 && last >= 0xd800 && last <= 0xdbff
        ? maxChunkChars - 1
        : maxChunkChars;
  }

  static bool _digit(int code) => code >= 48 && code <= 57;
}
