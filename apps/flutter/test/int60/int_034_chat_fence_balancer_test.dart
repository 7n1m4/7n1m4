// SPDX-License-Identifier: MIT

// Deterministic coverage of `balanceChatCodeFences` across streaming markdown
// edge cases. Each test verifies the full-text balance and convergence under
// incremental chunk streaming: feeding the text in chunks of several sizes,
// re-balancing the accumulated prefix after every chunk, always ends at the
// same full-text result and never throws.

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/features/chat/chat_fence_balancer.dart';

/// Returns `balanceChatCodeFences` applied to every accumulated prefix of
/// [text] as it arrives in [chunkSize]-sized chunks, plus the final full-text
/// balance. Mirrors a streaming consumer that re-balances after each chunk.
List<String> _streamBalances(String text, int chunkSize) {
  final balances = <String>[];
  var accumulated = '';
  var i = 0;
  while (i < text.length) {
    final end = i + chunkSize < text.length ? i + chunkSize : text.length;
    accumulated += text.substring(i, end);
    balances.add(balanceChatCodeFences(accumulated));
    i = end;
  }
  balances.add(balanceChatCodeFences(text));
  return balances;
}

void _expectBalancedAndStreaming(String text, String expected) {
  expect(balanceChatCodeFences(text), expected);
  for (final chunkSize in <int>[1, 3, 8]) {
    final streamed = _streamBalances(text, chunkSize);
    expect(streamed.last, expected);
    // Re-streaming the same chunks is deterministic.
    expect(_streamBalances(text, chunkSize), streamed);
  }
  if (text.isNotEmpty) {
    final streamed = _streamBalances(text, text.length);
    expect(streamed.last, expected);
  }
}

void main() {
  group('int60_chat_fence_balancer_streaming', () {
    test('empty input stays empty under streaming', () {
      _expectBalancedAndStreaming('', '');
    });

    test('plain text with no fences is unchanged under streaming', () {
      _expectBalancedAndStreaming(
        'Hello world\nmore plain text\nand a final line',
        'Hello world\nmore plain text\nand a final line',
      );
    });

    test('balanced triple-backtick block with language tag is unchanged', () {
      _expectBalancedAndStreaming(
        '```dart\nvoid main() {\n  print("hi");\n}\n```',
        '```dart\nvoid main() {\n  print("hi");\n}\n```',
      );
    });

    test('unclosed triple-backtick block gets a closer right after the opener', () {
      _expectBalancedAndStreaming(
        '```dart\ncode',
        '```dart\n```\ncode',
      );
    });

    test('unclosed tilde fence gets a tilde closer', () {
      _expectBalancedAndStreaming(
        '~~~\ncode',
        '~~~\n~~~\ncode',
      );
    });

    test('four-plus backtick fence: longer closer closes, shorter does not', () {
      // Equal-length backtick run closes the 4-backtick opener.
      _expectBalancedAndStreaming(
        '````\nx\n````',
        '````\nx\n````',
      );
      // Longer closer closes the shorter opener.
      _expectBalancedAndStreaming(
        '```\ncode\n````\nafter',
        '```\ncode\n````\nafter',
      );
      // Shorter closer does not close the longer opener; it becomes its own opener.
      _expectBalancedAndStreaming(
        '````\ncode\n```\nafter',
        '````\n````\ncode\n```\n```\nafter',
      );
    });

    test('nested fences: inner fence is not revisited, trailing unclosed is closed', () {
      _expectBalancedAndStreaming(
        '```\n```js\ncode\n```\n```\nafter',
        '```\n```js\ncode\n```\n```\n```\nafter',
      );
    });

    test('three-space indented fence keeps indentation; four-space is not a fence', () {
      _expectBalancedAndStreaming(
        '   ```\ncode',
        '   ```\n   ```\ncode',
      );
      _expectBalancedAndStreaming(
        '    ```\ncode',
        '    ```\ncode',
      );
    });

    test('inline single backticks are not block fences', () {
      _expectBalancedAndStreaming('`code`', '`code`');
      _expectBalancedAndStreaming(
        'some `code` here and `more` there',
        'some `code` here and `more` there',
      );
    });

    test('Unicode plain text and Unicode fence info strings are preserved', () {
      _expectBalancedAndStreaming('héllo\nwörld\n日本語', 'héllo\nwörld\n日本語');
      _expectBalancedAndStreaming(
        '```日本語\ncode',
        '```日本語\n```\ncode',
      );
    });

    test('blockquoted fence gets a quoted closer', () {
      _expectBalancedAndStreaming(
        '> ```\n> code',
        '> ```\n> ```\n> code',
      );
    });

    test('CRLF line endings are normalized and unclosed fences balanced', () {
      _expectBalancedAndStreaming(
        '```\r\ncode\r\n',
        '```\n```\ncode\n',
      );
    });

    test('an unclosed fence that is the last line gets a closer appended', () {
      _expectBalancedAndStreaming(
        'text\n```',
        'text\n```\n```',
      );
    });

    test('streaming intermediate balances never throw and are stable', () {
      const text = 'before\n```dart\ncode\nmid\n~~~\nmore\nafter';
      final expected = balanceChatCodeFences(text);
      for (final chunkSize in <int>[1, 2, 5, 100]) {
        final streamed = _streamBalances(text, chunkSize);
        expect(streamed.last, expected);
        expect(streamed, _streamBalances(text, chunkSize));
      }
    });
  });
}
