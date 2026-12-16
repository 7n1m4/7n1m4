// SPDX-License-Identifier: MIT

// Deterministic coverage of ACT marker stripping (`stripMarkers`) and the
// producer-content ACT sanitizer under incremental chunked streaming. Each
// streaming test feeds the text in chunks of several sizes, re-strips the
// accumulated prefix after every chunk, and asserts the final result equals
// the full-text result and is deterministic across re-streams.

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/features/chat/chat_message_display.dart';
import 'package:anima_control/features/chat/producer_suggestions.dart';

/// Returns `stripMarkers` applied to every accumulated prefix of [text] as it
// arrives in [chunkSize]-sized chunks, plus the final full-text strip.
List<String> _streamStripped(String text, int chunkSize) {
  final stripped = <String>[];
  var accumulated = '';
  var i = 0;
  while (i < text.length) {
    final end = i + chunkSize < text.length ? i + chunkSize : text.length;
    accumulated += text.substring(i, end);
    stripped.add(stripMarkers(accumulated));
    i = end;
  }
  stripped.add(stripMarkers(text));
  return stripped;
}

void _expectStrippedAndStreaming(String text, String expected) {
  expect(stripMarkers(text), expected);
  for (final chunkSize in const <int>[1, 3, 8]) {
    final streamed = _streamStripped(text, chunkSize);
    expect(streamed.last, expected);
    // Re-streaming the same chunks is deterministic.
    expect(_streamStripped(text, chunkSize), streamed);
  }
  if (text.isNotEmpty) {
    final streamed = _streamStripped(text, text.length);
    expect(streamed.last, expected);
  }
}

void main() {
  group('int60_act_marker_strip_display', () {
    test('empty input stays empty under streaming', () {
      _expectStrippedAndStreaming('', '');
    });

    test('plain text with no markers is unchanged under streaming', () {
      _expectStrippedAndStreaming(
        'Hello world\nmore plain text\nand a final line',
        'Hello world\nmore plain text\nand a final line',
      );
    });

    test('closed normalized ACT marker is stripped', () {
      expect(stripMarkers('<|ACT:sad|>'), '');
      expect(stripMarkers('Say <|ACT:sad|> hello'), 'Say  hello');
    });

    test('ACTOR, DELAY and STICKER closed markers are stripped', () {
      expect(stripMarkers('<|ACTOR:happy|>'), '');
      expect(stripMarkers('<|DELAY:500|>'), '');
      expect(stripMarkers('<|STICKER:sticker_1|>'), '');
      expect(
        stripMarkers('<|ACTOR:happy|><|DELAY:500|><|STICKER:sticker_1|>'),
        '',
      );
    });

    test('bare ACT-family tags are stripped (legacy span behavior)', () {
      expect(stripMarkers('<|ACT>'), '');
      expect(stripMarkers('<|ACTOR>'), '');
      expect(stripMarkers('<|DELAY>'), '');
      expect(stripMarkers('<|STICKER>'), '');
    });

    test('plain-> close strips ACT family but preserves non-ACT', () {
      expect(stripMarkers('<|ACT:sad>keep<|ACTOR:happy>'), 'keep');
      // Non-ACT plain-> close is not a legacy marker and has no |> closer.
      expect(stripMarkers('<|OTHER:thing>'), '<|OTHER:thing>');
    });

    test('closed non-ACT markers are stripped by the normalized pass', () {
      expect(stripMarkers('<|OTHER:thing|>'), '');
      expect(stripMarkers('<|WEIRD:stuff|>'), '');
    });

    test('JSON markers, including multiline, are stripped', () {
      expect(
        stripMarkers('<|ACT: { "emotion": "sad" }>'),
        '',
      );
      expect(
        stripMarkers('<|ACT: {\n  "emotion": "sad"\n}>\nafter'),
        '\nafter',
      );
      expect(
        stripMarkers('<|STICKER: {\n  "pack": "x"\n}> before'),
        ' before',
      );
    });

    test('stripping is case-insensitive', () {
      expect(stripMarkers('<|ACT:sad|>'), '');
      expect(stripMarkers('<|act:sad|>'), '');
      expect(stripMarkers('<|Actor:Happy|>'), '');
      expect(stripMarkers('<|LLM_FOO:bar|>'), '');
    });

    test('surrounding text and markdown are preserved', () {
      expect(
        stripMarkers('# Hi\n\n<|ACT:sad|>\n\n**bold** <|ACTOR:happy|>'),
        '# Hi\n\n\n\n**bold** ',
      );
      expect(
        stripMarkers('inline `code` and <|ACT:sad|> [link](url)'),
        'inline `code` and  [link](url)',
      );
    });

    test('a marker split across chunks still converges to the full result', () {
      _expectStrippedAndStreaming('lead <|ACT:sad|> trail', 'lead  trail');
      _expectStrippedAndStreaming(
        'a<|ACT: {\n  "k": "v"\n}>b',
        'ab',
      );
    });

    test('streaming intermediate strips never throw and are stable', () {
      const text = 'x <|ACT:sad|> y <|ACTOR:happy|> z';
      final expected = stripMarkers(text);
      for (final chunkSize in const <int>[1, 2, 5, 17]) {
        final streamed = _streamStripped(text, chunkSize);
        expect(streamed.last, expected);
        expect(_streamStripped(text, chunkSize), streamed);
      }
    });

    test('sanitizeProducerContent collapses ACT tags and bracket spans', () {
      expect(
        sanitizeProducerContent('User: <|ACT:sad|> hello [mood]'),
        'User: hello',
      );
      expect(
        sanitizeProducerContent('<|ACTOR:happy|><|STICKER:s|>[x]'),
        '',
      );
    });

    test('sanitizeProducerContent leaves plain text unchanged', () {
      expect(
        sanitizeProducerContent('Hello world\nmore text'),
        'Hello world more text',
      );
      expect(sanitizeProducerContent('   spaced   out   '), 'spaced out');
    });
  });
}
