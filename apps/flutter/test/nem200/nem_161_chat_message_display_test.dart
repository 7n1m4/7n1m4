// SPDX-License-Identifier: MIT
// nem200: edge cases for chat_message_display.dart public API (stripMarkers).
// Deterministic, pure Dart: no widget pump, no theme, no clock.

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/features/chat/chat_message_display.dart';

void main() {
  group('stripMarkers edge cases', () {
    test('empty and whitespace-only strings pass through unchanged', () {
      expect(stripMarkers(''), '');
      expect(stripMarkers('   '), '   ');
      expect(stripMarkers('\n\t \r'), '\n\t \r');
    });

    test('text with no marker syntax is returned exactly', () {
      expect(stripMarkers('Hello, world! 42 @#^&'),
          'Hello, world! 42 @#^&');
      expect(stripMarkers('plain < text > more'), 'plain < text > more');
    });

    test('code fences and backtick spans pass through untouched', () {
      const fence = '''```dart
void main() {
  print('hi');
}
```''';
      expect(stripMarkers(fence), fence);
      expect(
        stripMarkers('`inline <|not a closed marker`'),
        '`inline <|not a closed marker`',
      );
    });

    test('markers at start, middle, end, and as the whole string', () {
      expect(stripMarkers('<|ACT:start>rest'), 'rest');
      expect(stripMarkers('rest<|ACT:end>'), 'rest');
      expect(stripMarkers('pre<|ACT:mid>post'), 'prepost');
      expect(stripMarkers('<|ACT:whole>'), '');
      expect(stripMarkers('<|ACT>'), '');
    });

    test('adjacent and multiple markers all strip', () {
      expect(stripMarkers('<|ACT:a><|ACT:b>'), '');
      expect(
        stripMarkers('<|ACT:a>x<|ACTOR:b>y<|DELAY 100ms>z'),
        'xyz',
      );
      expect(stripMarkers('<|Act:Hi><|act:lo>'), '');
    });

    test('whitespace and newlines around stripped markers are preserved', () {
      expect(stripMarkers('pre <|ACT:hi> post'), 'pre  post');
      expect(stripMarkers('a\n<|ACT:hi>\nb'), 'a\n\nb');
      expect(stripMarkers('\t<|ACT:hi>\t'), '\t\t');
    });

    test('closed markers stop lazily at the first |> or |}', () {
      expect(stripMarkers('<|ACT|x|>y'), 'y');
      expect(stripMarkers('<|ACT|x|}y'), 'y');
      expect(stripMarkers('<|ACT|a|>b<|ACT|c|>'), 'b');
    });

    test('malformed and unclosed markers are preserved verbatim', () {
      expect(stripMarkers('<|ACT:hi'), '<|ACT:hi');
      expect(stripMarkers('<|llm_>'), '<|llm_>');
      expect(stripMarkers('<|OTHER:thing>'), '<|OTHER:thing>');
      expect(stripMarkers('<|ACT:bye>'), '');
      expect(stripMarkers('<|ACT:ok><|ACT:nope>'), '');
      expect(stripMarkers('<|ACT:ok><|ACT:nope<|'), '<|ACT:nope<|');
    });

    test('unicode and emoji around markers survive exactly', () {
      expect(stripMarkers('🙂<|ACT:hi>🎉'), '🙂🎉');
      expect(stripMarkers('héllo <|ACTOR: bonjour> wörld'), 'héllo  wörld');
      expect(stripMarkers('日本語<|ACT:marque>한글'), '日本語한글');
    });

    test('stripping is idempotent on mixed marker input', () {
      const mixed = '<|ACT:hi>pre<|llm_foo:bar>post<|ACT|x|>z';
      expect(stripMarkers(mixed), 'prez');
      expect(stripMarkers(stripMarkers(mixed)), stripMarkers(mixed));
    });
  });
}
