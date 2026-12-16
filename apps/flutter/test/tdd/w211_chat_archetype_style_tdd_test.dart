// SPDX-License-Identifier: MIT
// ignore: deprecated_member_use
import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/features/chat/chat_archetype_style.dart';
import 'package:anima_control/theme/app_theme.dart';

Map<String, dynamic> cardWith(Object? value, {bool wrapped = false}) {
  final bare = <String, dynamic>{
    'extensions': <String, dynamic>{
      'airi': <String, dynamic>{
        'rwkv': <String, dynamic>{'archetype': value},
      },
    },
  };
  return wrapped ? <String, dynamic>{'data': bare} : bare;
}

void main() {
  group('ArchetypeStyle value object', () {
    test('isNeutral depends only on border emptiness', () {
      expect(
        const ArchetypeStyle(border: '', bg: '#ffffff15', glow: '#fff').isNeutral,
        isTrue,
      );
      expect(
        const ArchetypeStyle(border: '#12345678', bg: '', glow: '').isNeutral,
        isFalse,
      );
      expect(
        const ArchetypeStyle(border: ' ', bg: '', glow: '').isNeutral,
        isFalse,
      );
    });

    test('stores all three fields verbatim including case', () {
      const s = ArchetypeStyle(border: '#AaBbCcDd', bg: 'x', glow: 'Y');
      expect(s.border, '#AaBbCcDd');
      expect(s.bg, 'x');
      expect(s.glow, 'Y');
    });
  });

  group('styleFor edge keys', () {
    test('null, empty, whitespace, case variants are the same neutral object', () {
      final neutral = styleFor(null);
      for (final k in <String?>[
        '', ' ', '  happy', 'happy ', 'HAPPY', 'Happy', 'hAppy',
        'happy\n', 'happyy', 'happ', 'happy0', 'unknown', 'neutral', '🙂',
      ]) {
        expect(identical(styleFor(k), neutral), isTrue, reason: 'key=$k');
        expect(styleFor(k).border, '', reason: 'key=$k');
        expect(styleFor(k).bg, '', reason: 'key=$k');
        expect(styleFor(k).glow, '', reason: 'key=$k');
        expect(styleFor(k).isNeutral, isTrue, reason: 'key=$k');
      }
    });

    test('every known key is non-neutral and distinct from neutral', () {
      for (final k in const ['happy','sad','angry','surprised','thinking','flustered','relaxed']) {
        expect(styleFor(k).isNeutral, isFalse, reason: k);
        expect(identical(styleFor(k), styleFor(null)), isFalse, reason: k);
        // border/bg/glow share the RGB stem, differing only in alpha nibble pairs
        final b = styleFor(k).border;
        expect(b.substring(1, 7), styleFor(k).bg.substring(1, 7), reason: k);
        expect(b.substring(1, 7), styleFor(k).glow.substring(1, 7), reason: k);
        expect(b.startsWith('#'), isTrue);
        expect(b.length, 9);
      }
    });

    test('surprised and thinking have unique alpha pairings vs the rest', () {
      expect(styleFor('surprised').border.endsWith('90'), isTrue);
      expect(styleFor('surprised').bg.endsWith('20'), isTrue);
      expect(styleFor('surprised').glow.endsWith('40'), isTrue);
      expect(styleFor('thinking').bg.endsWith('10'), isTrue);
      expect(styleFor('thinking').glow.endsWith('20'), isTrue);
      for (final k in const ['happy','sad','angry','flustered','relaxed']) {
        expect(styleFor(k).bg.endsWith('15'), isTrue, reason: k);
        expect(styleFor(k).glow.endsWith('30'), isTrue, reason: k);
        expect(styleFor(k).border.endsWith('80'), isTrue, reason: k);
      }
    });
  });

  group('archetypeKeyFromCard fall-through and typing', () {
    test('whitespace-only and case-preserved strings returned verbatim', () {
      expect(archetypeKeyFromCard(cardWith(' ')), ' ');
      expect(archetypeKeyFromCard(cardWith('HAPPY')), 'HAPPY');
      expect(archetypeKeyFromCard(cardWith(' happy ')), ' happy ');
      expect(archetypeKeyFromCard(cardWith('🙂')), '🙂');
    });

    test('invalid bare value falls through to valid data envelope', () {
      final card = <String, dynamic>{
        ...cardWith(42),
        'data': cardWith('relaxed', wrapped: false) ,
      };
      // data value replaces: build explicitly
      card['data'] = <String, dynamic>{
        'extensions': <String, dynamic>{
          'airi': <String, dynamic>{
            'rwkv': <String, dynamic>{'archetype': 'relaxed'},
          },
        },
      };
      expect(archetypeKeyFromCard(card), 'relaxed');
    });

    test('empty-string bare value falls through to data envelope', () {
      final card = cardWith('');
      card['data'] = cardWith('flustered');
      expect(archetypeKeyFromCard(card), 'flustered');
    });

    test('non-map intermediate levels in bare root fall through to data', () {
      final card = <String, dynamic>{
        'extensions': 'bogus',
        'data': cardWith('thinking'),
      };
      expect(archetypeKeyFromCard(card), 'thinking');
    });

    test('bool/double/list/map archetype values rejected in both envelopes', () {
      for (final v in <Object?>[true, false, 3.14, 0, <int>[1], <String, dynamic>{'a': 1}]) {
        expect(archetypeKeyFromCard(cardWith(v)), isNull, reason: '$v');
        expect(archetypeKeyFromCard(cardWith(v, wrapped: true)), isNull, reason: 'wrapped $v');
      }
    });

    test('missing each intermediate level yields null, not throw', () {
      expect(archetypeKeyFromCard(<String, dynamic>{'data': <String, dynamic>{}}), isNull);
      expect(archetypeKeyFromCard(<String, dynamic>{
        'extensions': <String, dynamic>{'airi': <String, dynamic>{}},
      }), isNull);
      expect(archetypeKeyFromCard(<String, dynamic>{
        'extensions': <String, dynamic>{
          'airi': <String, dynamic>{'rwkv': null},
        },
      }), isNull);
      expect(archetypeKeyFromCard(<String, dynamic>{'data': null}), isNull);
      expect(archetypeKeyFromCard(<String, dynamic>{'data': 42}), isNull);
      expect(archetypeKeyFromCard(<String, dynamic>{'extensions': null}), isNull);
    });

    test('Map with non-String keys is not accepted as String map level', () {
      final card = <String, dynamic>{
        'extensions': <dynamic, dynamic>{
          'airi': <String, dynamic>{
            'rwkv': <String, dynamic>{'archetype': 'happy'},
          },
        },
      };
      expect(archetypeKeyFromCard(card), isNull);
    });

    test('extracted key feeds styleFor: case-preserved unknown becomes neutral', () {
      final key = archetypeKeyFromCard(cardWith('HAPPY'));
      expect(key, 'HAPPY');
      expect(styleFor(key).isNeutral, isTrue);
      expect(styleFor(archetypeKeyFromCard(cardWith('happy'))).border, '#10b98180');
    });

    test('unrelated top-level keys ignored', () {
      final card = cardWith('angry');
      card['name'] = 'happy';
      card['mood'] = 'sad';
      (card['extensions'] as Map<String, dynamic>)['other'] = 1;
      expect(archetypeKeyFromCard(card), 'angry');
    });
  });

  group('surfaceColorFor matrix', () {
    test('user overrides every key variant identically', () {
      final expected = AppTheme.subtle.withValues(alpha: 0.2);
      for (final k in <String?>[null, '', 'happy', 'HAPPY', 'unknown', 'surprised']) {
        expect(surfaceColorFor(archetypeKey: k, isUser: true), expected, reason: '$k');
      }
    });

    test('assistant neutral variants all equal AppTheme.surface', () {
      for (final k in <String?>[null, '', ' ', 'HAPPY', 'nope']) {
        expect(surfaceColorFor(archetypeKey: k, isUser: false), AppTheme.surface, reason: '$k');
      }
    });

    test('assistant known keys blend bg over surface, distinct per key', () {
      // _colorFromHex equivalent: #RRGGBBAA -> Color.fromARGB(AA,RR,GG,BB)
      Color c(int a, int v) => Color.fromARGB(a, (v >> 16) & 255, (v >> 8) & 255, v & 255);
      final cases = <String, Color>{
        'happy': c(0x15, 0x10b981),
        'sad': c(0x15, 0x3b82f6),
        'angry': c(0x15, 0xf43f5e),
        'surprised': c(0x20, 0xa855f7),
        'thinking': c(0x10, 0xf59e0b),
        'flustered': c(0x15, 0xf472b6),
        'relaxed': c(0x15, 0x14b8a6),
      };
      final seen = <Color>{};
      cases.forEach((k, bg) {
        final got = surfaceColorFor(archetypeKey: k, isUser: false);
        expect(got, Color.alphaBlend(bg, AppTheme.surface), reason: k);
        expect(got, isNot(AppTheme.surface), reason: k);
        // alpha-blend over opaque surface stays opaque
        expect((got.a * 255).round().clamp(0, 255), 255, reason: '$k opaque');
        seen.add(got);
      });
      expect(seen.length, cases.length);
    });

    test('surface differs user vs assistant for same known key', () {
      expect(
        surfaceColorFor(archetypeKey: 'happy', isUser: true),
        isNot(surfaceColorFor(archetypeKey: 'happy', isUser: false)),
      );
    });
  });

  group('bubbleDecorationFor matrix', () {
    test('each known key: exact ARGB color/border/glow, width 2 blur 15', () {
      final cases = <String, (int, int, int)>{
        // borderARGB, bgARGB, glowARGB encoded as 0xAARRGGBB
        'happy': (0x8010B981, 0x1510B981, 0x3010B981),
        'sad': (0x803B82F6, 0x153B82F6, 0x303B82F6),
        'angry': (0x80F43F5E, 0x15F43F5E, 0x30F43F5E),
        'surprised': (0x90A855F7, 0x20A855F7, 0x40A855F7),
        'thinking': (0x80F59E0B, 0x10F59E0B, 0x20F59E0B),
        'flustered': (0x80F472B6, 0x15F472B6, 0x30F472B6),
        'relaxed': (0x8014B8A6, 0x1514B8A6, 0x3014B8A6),
      };
      final decs = <String, BoxDecoration>{};
      cases.forEach((k, v) {
        final d = bubbleDecorationFor(archetypeKey: k, isUser: false);
        decs[k] = d;
        expect(d.color, Color(v.$2), reason: '$k bg');
        expect(d.border, Border.all(color: Color(v.$1), width: 2), reason: '$k border');
        expect(d.boxShadow, [BoxShadow(color: Color(v.$3), blurRadius: 15)], reason: '$k glow');
        expect((d.border! as Border).top.width, 2.0);
        expect(d.boxShadow!.single.blurRadius, 15.0);
      });
      // pairwise distinct decorations
      expect(decs.values.toSet().length, cases.length);
    });

    test('case/whitespace near-miss keys are fully neutral assistant decorations', () {
      for (final k in <String?>[null, '', 'Happy', 'HAPPY', ' happy', 'happy ', 'sadness']) {
        final d = bubbleDecorationFor(archetypeKey: k, isUser: false);
        expect(d, const BoxDecoration(), reason: '$k');
        expect(d.color, isNull);
        expect(d.border, isNull);
        expect(d.boxShadow, isNull);
      }
    });

    test('user decoration identical for null/known/unknown; no border/shadow', () {
      final expected = BoxDecoration(color: AppTheme.subtle.withValues(alpha: 0.2));
      for (final k in <String?>[null, '', 'happy', 'unknown', 'HAPPY']) {
        final d = bubbleDecorationFor(archetypeKey: k, isUser: true);
        expect(d, expected, reason: '$k');
        expect(d.border, isNull);
        expect(d.boxShadow, isNull);
        expect((d.color!.a * 255).round().clamp(0, 255), 51);
      }
    });

    test('extracted card key drives decoration end-to-end', () {
      final d = bubbleDecorationFor(
        archetypeKey: archetypeKeyFromCard(cardWith('relaxed', wrapped: true)),
        isUser: false,
      );
      expect(d.color, const Color(0x1514B8A6));
      final bad = bubbleDecorationFor(
        archetypeKey: archetypeKeyFromCard(cardWith(99)),
        isUser: false,
      );
      expect(bad, const BoxDecoration());
    });
  });

  group('ArchetypeStyledBubble widget', () {
    Future<BoxDecoration> pumpBubble(WidgetTester tester, String? key, bool isUser, String label) async {
      await tester.pumpWidget(MaterialApp(
        home: ArchetypeStyledBubble(archetypeKey: key, isUser: isUser, child: Text(label)),
      ));
      expect(find.text(label), findsOneWidget);
      return tester.widget<DecoratedBox>(find.byKey(const Key('archetype-styled-bubble'))).decoration as BoxDecoration;
    }

    testWidgets('renders child and exposes constructor fields', (tester) async {
      const w = ArchetypeStyledBubble(archetypeKey: 'angry', isUser: false, child: Text('hi'));
      expect(w.archetypeKey, 'angry');
      expect(w.isUser, isFalse);
      await tester.pumpWidget(const MaterialApp(home: w));
      expect(find.text('hi'), findsOneWidget);
      expect(find.byType(ArchetypeStyledBubble), findsOneWidget);
    });

    testWidgets('user bubble: fixed color, no border/shadow regardless of key', (tester) async {
      final d = await pumpBubble(tester, 'angry', true, 'mine');
      expect(d, BoxDecoration(color: AppTheme.subtle.withValues(alpha: 0.2)));
      expect(d.border, isNull);
      expect(d.boxShadow, isNull);
    });

    testWidgets('neutral assistant bubble: empty decoration, child still shown', (tester) async {
      for (final k in <String?>[null, 'unknown', 'HAPPY']) {
        final d = await pumpBubble(tester, k, false, 'plain-$k');
        expect(d, const BoxDecoration(), reason: '$k');
      }
    });

    testWidgets('two sibling bubbles keep independent decorations', (tester) async {
      await tester.pumpWidget(const MaterialApp(
        home: Column(children: [
          ArchetypeStyledBubble(key: Key('b1'), archetypeKey: 'happy', isUser: false, child: Text('one')),
          ArchetypeStyledBubble(key: Key('b2'), archetypeKey: 'sad', isUser: true, child: Text('two')),
        ]),
      ));
      BoxDecoration dec(String k) =>
          tester.widget<DecoratedBox>(find.descendant(of: find.byKey(Key(k)), matching: find.byKey(const Key('archetype-styled-bubble')))).decoration as BoxDecoration;
      expect(find.text('one'), findsOneWidget);
      expect(find.text('two'), findsOneWidget);
      expect(dec('b1').color, const Color(0x1510B981));
      expect(dec('b2'), BoxDecoration(color: AppTheme.subtle.withValues(alpha: 0.2)));
      expect(dec('b1'), isNot(dec('b2')));
    });

    testWidgets('non-text child (icon container) is rendered inside bubble', (tester) async {
      await tester.pumpWidget(const MaterialApp(
        home: ArchetypeStyledBubble(
          archetypeKey: 'thinking',
          isUser: false,
          child: SizedBox(key: Key('inner'), width: 12, height: 12),
        ),
      ));
      expect(find.byKey(const Key('inner')), findsOneWidget);
      final d = tester.widget<DecoratedBox>(find.byKey(const Key('archetype-styled-bubble'))).decoration as BoxDecoration;
      expect(d.color, const Color(0x10F59E0B));
      expect(tester.takeException(), isNull);
    });
  });
}
