// SPDX-License-Identifier: MIT

// ignore: deprecated_member_use
import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/features/chat/chat_archetype_style.dart';
import 'package:anima_control/legacy/chat/chat_message_display.dart';

void main() {
  group('stripMarkers edge depth', () {
    test('empty and whitespace-only strings pass through unchanged', () {
      expect(stripMarkers(''), '');
      expect(stripMarkers('   '), '   ');
      expect(stripMarkers('\n\t\n'), '\n\t\n');
      expect(stripMarkers(' \r\n '), ' \r\n ');
    });

    test('text with no marker syntax is returned exactly', () {
      expect(stripMarkers('plain prose, no angles'), 'plain prose, no angles');
      expect(stripMarkers('a < B and C > D'), 'a < B and C > D');
      expect(stripMarkers('[ACT] {DELAY} (STICKER)'), '[ACT] {DELAY} (STICKER)');
      expect(stripMarkers('<ACTOR> without pipes'), '<ACTOR> without pipes');
      expect(stripMarkers('closing |> alone stays'), 'closing |> alone stays');
    });

    test('marker at start, at end, and as the whole string', () {
      expect(stripMarkers('<|ACT|>hello'), 'hello');
      expect(stripMarkers('hello<|ACT|>'), 'hello');
      expect(stripMarkers('<|ACT|>'), '');
      expect(stripMarkers('<|DELAY 500|>'), '');
      expect(stripMarkers('<|ACT>hello<|STICKER>'), 'hello');
    });

    test('adjacent and multiple markers all strip', () {
      expect(stripMarkers('<|ACT|><|ACTOR|><|DELAY|>'), '');
      expect(stripMarkers('a<|1|>b<|2|>c<|3|>d'), 'abcd');
      expect(stripMarkers('a<||>b'), 'ab');
      expect(stripMarkers('<||>'), '');
    });

    test('whitespace and newlines around stripped markers are preserved', () {
      expect(stripMarkers('a <|ACT|> b'), 'a  b');
      expect(stripMarkers('a\n<|ACT|>\nb'), 'a\n\nb');
      expect(stripMarkers('  <|ACT|>  '), '    ');
      expect(stripMarkers('a\t<|ACTOR x|>\tb'), 'a\t\tb');
      expect(stripMarkers('line1<|ACT|>\nline2<|ACTOR x>\nline3'),
          'line1\nline2\nline3');
    });

    test('closed markers tolerate spaces, attrs and > in content', () {
      expect(stripMarkers('a<|ACTOR name="x" mood=happy|>b'), 'ab');
      expect(stripMarkers('a<| thinking stuff |>b'), 'ab');
      expect(stripMarkers('a<|a>b|>c'), 'ac');
      expect(stripMarkers('<<|ACT|>>'), '<>');
      expect(stripMarkers('a<|x\r\ny|>b'), 'ab');
    });

    test('lazy close stops at the first |> leaving later text intact', () {
      expect(stripMarkers('x<|a<|b|>c|>y'), 'xc|>y');
      expect(stripMarkers('x<|a|>keep|>y'), 'xkeep|>y');
    });

    test('malformed and unclosed markers are preserved verbatim', () {
      expect(stripMarkers('a<|ACT'), 'a<|ACT');
      expect(stripMarkers('a<|'), 'a<|');
      expect(stripMarkers('a<|>b'), 'a<|>b');
      expect(stripMarkers('a< |ACT|>b'), 'a< |ACT|>b');
      expect(stripMarkers('a<| llm_a>b'), 'a<| llm_a>b');
      expect(stripMarkers('a<|ACT\n>b'), 'a<|ACT\n>b');
      expect(stripMarkers('a<|ACT\r>b'), 'a<|ACT\r>b');
    });

    test('legacy plain-> markers strip with attrs and mixed case', () {
      expect(stripMarkers('a<|ACTOR  foo=bar baz>b'), 'ab');
      expect(stripMarkers('a<|delay 100>b'), 'ab');
      expect(stripMarkers('a<|Sticker id=1>b'), 'ab');
      expect(stripMarkers('a<|LLM_abc-def:1>b'), 'ab');
      expect(stripMarkers('a<|ActOr>b'), 'ab');
      expect(stripMarkers('a<|ACT>rest>'), 'arest>');
    });

    test('legacy prefix families match by prefix, llm_ requires a suffix char', () {
      expect(stripMarkers('a<|ACTORS>b'), 'ab');
      expect(stripMarkers('a<|ACTIVITY>b'), 'ab');
      expect(stripMarkers('a<|llm_a>b'), 'ab');
      expect(stripMarkers('a<|llm_>b'), 'a<|llm_>b');
      expect(stripMarkers('a<|llm b>c'), 'a<|llm b>c');
    });

    test('legacy families outside the whitelist are preserved', () {
      expect(stripMarkers('a<|THINKING>b'), 'a<|THINKING>b');
      expect(stripMarkers('a<|FOO bar>b'), 'a<|FOO bar>b');
      expect(stripMarkers('a<|EMOTION x>b'), 'a<|EMOTION x>b');
    });

    test('unicode and emoji around markers survive exactly', () {
      expect(stripMarkers('雪<|ACT|>café 😀<|DELAY 1>naïve'), '雪café 😀naïve');
      expect(
        stripMarkers('— façade <|ACTOR\n雪 descends\n|> —'),
        '— façade  —',
      );
    });

    test('stripping is idempotent on mixed marker input', () {
      const raw = 'a<|ACT|>b<|ACTOR x>c<|oops\nd<|DELAY 5>e';
      expect(stripMarkers(raw), 'abc<|oops\nde');
      expect(stripMarkers(stripMarkers(raw)), stripMarkers(raw));
    });
  });

  group('re-exported styleFor exact table via chat_message_display', () {
    test('each known key resolves to its exact ported hex tokens', () {
      const expected = <String, List<String>>{
        'happy': ['#10b98180', '#10b98115', '#10b98130'],
        'sad': ['#3b82f680', '#3b82f615', '#3b82f630'],
        'angry': ['#f43f5e80', '#f43f5e15', '#f43f5e30'],
        'surprised': ['#a855f790', '#a855f720', '#a855f740'],
        'thinking': ['#f59e0b80', '#f59e0b10', '#f59e0b20'],
        'flustered': ['#f472b680', '#f472b615', '#f472b630'],
        'relaxed': ['#14b8a680', '#14b8a615', '#14b8a630'],
      };
      expected.forEach((key, tokens) {
        final style = styleFor(key);
        expect(style.border, tokens[0], reason: key);
        expect(style.bg, tokens[1], reason: key);
        expect(style.glow, tokens[2], reason: key);
        expect(style.isNeutral, isFalse, reason: key);
      });
    });

    test('unknown, empty and padded keys are neutral with empty tokens', () {
      for (final key in <String?>[null, '', ' happy', 'happy ', 'HAPPY', 'joy']) {
        final style = styleFor(key);
        expect(style.border, '', reason: '$key');
        expect(style.bg, '', reason: '$key');
        expect(style.glow, '', reason: '$key');
        expect(style.isNeutral, isTrue, reason: '$key');
      }
    });

    test('ArchetypeStyle constructed directly keeps exact fields', () {
      const style = ArchetypeStyle(border: '#01020304', bg: '#05060708', glow: '#090a0b0c');
      expect(style.border, '#01020304');
      expect(style.bg, '#05060708');
      expect(style.glow, '#090a0b0c');
      expect(style.isNeutral, isFalse);
      expect(const ArchetypeStyle(border: '', bg: 'x', glow: 'y').isNeutral, isTrue);
    });
  });

  group('re-exported bubbleDecorationFor exact colors', () {
    test('angry decoration has exact ARGB color, 2px border and glow', () {
      final d = bubbleDecorationFor(archetypeKey: 'angry', isUser: false);
      expect(d.color, const Color(0x15F43F5E));
      expect(d.border, Border.all(color: const Color(0x80F43F5E), width: 2));
      expect(d.boxShadow, const <BoxShadow>[
        BoxShadow(color: Color(0x30F43F5E), blurRadius: 15),
      ]);
    });

    test('surprised uses 90/20/40 alphas unlike the other keys', () {
      final d = bubbleDecorationFor(archetypeKey: 'surprised', isUser: false);
      expect(d.color, const Color(0x20A855F7));
      expect(d.border, Border.all(color: const Color(0x90A855F7), width: 2));
      expect(d.boxShadow, const <BoxShadow>[
        BoxShadow(color: Color(0x40A855F7), blurRadius: 15),
      ]);
    });

    test('thinking decoration matches its amber tokens exactly', () {
      final d = bubbleDecorationFor(archetypeKey: 'thinking', isUser: false);
      expect(d.color, const Color(0x10F59E0B));
      expect(d.border, Border.all(color: const Color(0x80F59E0B), width: 2));
      expect(d.boxShadow, const <BoxShadow>[
        BoxShadow(color: Color(0x20F59E0B), blurRadius: 15),
      ]);
    });

    test('relaxed and flustered decorations differ in RGB, not just alpha', () {
      final relaxed = bubbleDecorationFor(archetypeKey: 'relaxed', isUser: false);
      final flustered = bubbleDecorationFor(archetypeKey: 'flustered', isUser: false);
      expect(relaxed.color, const Color(0x1514B8A6));
      expect(flustered.color, const Color(0x15F472B6));
      expect(relaxed.border, Border.all(color: const Color(0x8014B8A6), width: 2));
      expect(flustered.border, Border.all(color: const Color(0x80F472B6), width: 2));
    });

    test('user decoration is identical for every key including known ones', () {
      final happyUser = bubbleDecorationFor(archetypeKey: 'happy', isUser: true);
      final nullUser = bubbleDecorationFor(archetypeKey: null, isUser: true);
      final angryUser = bubbleDecorationFor(archetypeKey: 'angry', isUser: true);
      expect(happyUser.color, nullUser.color);
      expect(angryUser.color, nullUser.color);
      expect(happyUser.border, isNull);
      expect(happyUser.boxShadow, isNull);
      expect(happyUser.color, isNot(const Color(0x1510B981)));
    });

    test('neutral assistant decoration is the empty BoxDecoration', () {
      for (final key in <String?>[null, '', 'unknown']) {
        final d = bubbleDecorationFor(archetypeKey: key, isUser: false);
        expect(d, const BoxDecoration(), reason: '$key');
        expect(d.color, isNull, reason: '$key');
        expect(d.border, isNull, reason: '$key');
        expect(d.boxShadow, isNull, reason: '$key');
      }
    });
  });

  group('re-exported ArchetypeStyledBubble via chat_message_display', () {
    testWidgets('explicit surprised key wins over marker text in child', (tester) async {
      await tester.pumpWidget(
        const MaterialApp(
          home: ArchetypeStyledBubble(
            archetypeKey: 'surprised',
            isUser: false,
            child: Text('<|ACT|>happy'),
          ),
        ),
      );
      final finder = find.byKey(const Key('archetype-styled-bubble'));
      expect(finder, findsOneWidget);
      final d = tester.widget<DecoratedBox>(finder).decoration as BoxDecoration;
      expect(d.color, const Color(0x20A855F7));
      expect(d.border, Border.all(color: const Color(0x90A855F7), width: 2));
      expect(find.text('<|ACT|>happy'), findsOneWidget);
    });

    testWidgets('user bubble ignores key and renders child unchanged', (tester) async {
      await tester.pumpWidget(
        const MaterialApp(
          home: ArchetypeStyledBubble(
            archetypeKey: 'angry',
            isUser: true,
            child: Text('mine'),
          ),
        ),
      );
      final finder = find.byKey(const Key('archetype-styled-bubble'));
      expect(finder, findsOneWidget);
      final d = tester.widget<DecoratedBox>(finder).decoration as BoxDecoration;
      expect(d.border, isNull);
      expect(d.boxShadow, isNull);
      expect(d.color, isNot(const Color(0x15F43F5E)));
      expect(find.text('mine'), findsOneWidget);
    });

    testWidgets('null key assistant bubble is undecorated but keeps child', (tester) async {
      await tester.pumpWidget(
        const MaterialApp(
          home: ArchetypeStyledBubble(
            archetypeKey: null,
            isUser: false,
            child: Text('plain reply'),
          ),
        ),
      );
      final finder = find.byKey(const Key('archetype-styled-bubble'));
      expect(finder, findsOneWidget);
      final d = tester.widget<DecoratedBox>(finder).decoration as BoxDecoration;
      expect(d, const BoxDecoration());
      expect(find.text('plain reply'), findsOneWidget);
    });

    testWidgets('happy assistant bubble carries exact tint border glow', (tester) async {
      await tester.pumpWidget(
        const MaterialApp(
          home: ArchetypeStyledBubble(
            archetypeKey: 'happy',
            isUser: false,
            child: Text('hi'),
          ),
        ),
      );
      final finder = find.byKey(const Key('archetype-styled-bubble'));
      final d = tester.widget<DecoratedBox>(finder).decoration as BoxDecoration;
      expect(d.color, const Color(0x1510B981));
      expect(d.border, Border.all(color: const Color(0x8010B981), width: 2));
      expect(d.boxShadow, const <BoxShadow>[
        BoxShadow(color: Color(0x3010B981), blurRadius: 15),
      ]);
    });
  });
}
