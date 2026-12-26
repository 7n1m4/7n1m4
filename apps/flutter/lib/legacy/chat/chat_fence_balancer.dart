// SPDX-License-Identifier: MIT

// Display-only balancing of unterminated Markdown code fences in chat bubbles.
// Pure and stateless: no Flutter imports, no widget or clock dependencies.
// The single entry point is `balanceChatCodeFences`.

/// Mirrors markdown 7.3.1's `codeFencePattern`: a backtick info string may not
/// contain backticks, while a tilde info string may contain anything. Leading
/// blockquote markers are part of the prefix so a quoted fence gets a quoted
/// closer. Precompiled once because it is matched against every line.
final RegExp _fencePattern = RegExp(
  r'^((?:[ ]{0,3}>[ ]?)*[ ]{0,3})(?:(`{3,})([^`]*)|(~{3,})(.*))$',
);

/// Number of blockquote markers in a fence prefix.
int _quoteDepth(String prefix) => prefix.split('>').length - 1;

/// Parsed components of one fence line, or `null` when [line] is not a fence.
({String prefix, String marker, String info})? _parseFence(String line) {
  final match = _fencePattern.firstMatch(line);
  if (match == null) return null;
  final backticks = match.group(2);
  return (
    prefix: match.group(1)!,
    marker: backticks ?? match.group(4)!,
    info: (backticks != null ? match.group(3)! : match.group(5)!).trim(),
  );
}

/// Whether [line] closes [opener]: empty info, the same blockquote depth, and
/// a marker of the same character with at least the opener's length.
bool _closes(
  String line,
  ({String prefix, String marker, String info}) opener,
) {
  final fence = _parseFence(line);
  if (fence == null || fence.info.isNotEmpty) return false;
  return _quoteDepth(fence.prefix) == _quoteDepth(opener.prefix) &&
      fence.marker.startsWith(opener.marker);
}

/// Closes unterminated fences right after their opener so GitHub-flavored
/// Markdown does not swallow the prose that follows them.
String balanceChatCodeFences(String text) {
  // Dart's RegExp `.` and `$` do not see a trailing `\r`, so normalize before
  // matching: a `\r\n` fence would otherwise never be recognized.
  final normalized = text.replaceAll('\r\n', '\n').replaceAll('\r', '\n');
  var lines = normalized.split('\n');

  // Clamp pathological pastes to a bounded preview instead of failing open:
  // the same loop balances the preview, then a visible marker records the cut.
  // A single trailing newline is a terminator, not an extra content line:
  // 2000 lines joined with '\n' and ending in '\n' must not be "truncated".
  final contentLines = normalized.endsWith('\n')
      ? lines.length - 1
      : lines.length;
  final truncated = contentLines > 2000 || normalized.length > 256 * 1024;
  if (truncated) {
    var charCap = normalized.length > 256 * 1024
        ? 256 * 1024
        : normalized.length;
    // Never end the clamp on a lone UTF-16 high surrogate.
    final lastUnit = normalized.codeUnitAt(charCap - 1);
    if (lastUnit >= 0xD800 && lastUnit <= 0xDBFF) charCap--;
    lines = normalized.substring(0, charCap).split('\n').take(2000).toList();
  }

  final lastContent = lines.lastIndexWhere((line) => line.trim().isNotEmpty);
  final out = <String>[];
  var closersAdded = 0;
  for (var i = 0; i < lines.length; i++) {
    final line = lines[i];
    out.add(line);
    if (closersAdded == 256) continue;
    final opener = _parseFence(line);
    if (opener == null) continue;

    // A matched block is verbatim, including any fence-like lines inside it.
    final end = lines.indexWhere((line) => _closes(line, opener), i + 1);
    if (end != -1) {
      while (i < end) {
        out.add(lines[++i]);
      }
      continue;
    }

    out.add('${opener.prefix}${opener.marker}');
    closersAdded++;
    // Markdown treats the last line's info as a language tag. Preserve it
    // as prose too when only blank lines follow a malformed fence.
    if (i == lastContent && opener.info.isNotEmpty) {
      out.add(opener.prefix + opener.info);
    }
  }
  final balanced = out.join('\n');
  return truncated ? '$balanced\n\n… (truncated)' : balanced;
}
