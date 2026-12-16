// SPDX-License-Identifier: MIT
// nem200: edge cases for chat_archetype_style.dart public API.
// Every archetype variant, unknown/null fallback, and style/color/typography
// resolution under dark and light themes (theme-independence).

import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/features/chat/chat_archetype_style.dart';
import 'package:anima_control/theme/app_theme.dart';

/// Expected exact ported hexes for each known archetype key (border/bg/glow).
const _expected = <String, ({String border, String bg, String glow})>{
  'happy': (border: '#10b98180', bg: '#10b98115', glow: '#10b98130'),
  'sad': (border: '#3b82f680', bg: '#3b82f615', glow: '#3b82f630'),
  'angry': (border: '#f43f5e80', bg: '#f43f5e15', glow: '#f43f5e30'),
  'surprised': (border: '#a855f790', bg: '#a855f720', glow: '#a855f740'),
  'thinking': (border: '#f59e0b80', bg: '#f59e0b10', glow: '#f59e0b20'),
  'flustered': (border: '#f472b680', bg: '#f472b615', glow: '#f472b630'),
  'relaxed': (border: '#14b8a680', bg: '#14b8a615', glow: '#14b8a630'),
};

const _knownKeys = <String>[
  'happy',
  'sad',
  'angry',
  'surprised',
  'thinking',
  'flustered',
  'relaxed',
];

void main() {
  group('ArchetypeStyle value object (fields verbatim, isNeutral)', () {
    test('isNeutral depends only on border emptiness', () {
      expect(
        const ArchetypeStyle(border: '', bg: '#ffffff15', glow: '#fff')
            .isNeutral,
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

  group('styleFor key -> exact style, theme-independent', () {
    test('every known key keeps exact ported hexes in dark and light', () {
      for (final brightness in <Brightness>[
        Brightness.dark,
        Brightness.light,
      ]) {
        // styleFor never consults Theme.of, so results are identical under
        // either brightness; assert deterministically per brightness.
        for (final key in _knownKeys) {
          final style = styleFor(key);
          final exp = _expected[key]!;
          expect(style.border, exp.border, reason: '$key border ($brightness)');
          expect(style.bg, exp.bg, reason: '$key bg ($brightness)');
          expect(style.glow, exp.glow, reason: '$key glow ($brightness)');
          expect(style.isNeutral, isFalse, reason: '$key neutral ($brightness)');
          // border/bg/glow share the RGB stem, alpha-only differences.
          expect(style.border.substring(1, 7), style.bg.substring(1, 7),
              reason: '$key rgb stem ($brightness)');
          expect(style.border.substring(1, 7), style.glow.substring(1, 7),
              reason: '$key rgb stem ($brightness)');
        }
      }
    });

    test('null and unknown/near-miss keys resolve to the neutral object', () {
      final neutral = styleFor(null);
      for (final key in <String?>[
        null,
        '',
        ' ',
        '  happy',
        'happy ',
        'HAPPY',
        'Happy',
        'hAppy',
        'happy\n',
        'happyy',
        'happ',
        'happy0',
        'unknown',
        'neutral',
        '🙂',
      ]) {
        expect(identical(styleFor(key), neutral), isTrue, reason: 'key=$key');
        expect(styleFor(key).border, '', reason: 'key=$key');
        expect(styleFor(key).bg, '', reason: 'key=$key');
        expect(styleFor(key).glow, '', reason: 'key=$key');
        expect(styleFor(key).isNeutral, isTrue, reason: 'key=$key');
      }
    });
  });

  group('archetypeKeyFromCard envelope edge cases', () {
    test('non-empty string returned verbatim regardless of case/whitespace/emoji', () {
      expect(
        archetypeKeyFromCard(<String, dynamic>{
          'extensions': <String, dynamic>{
            'airi': <String, dynamic>{
              'rwkv': <String, dynamic>{'archetype': ' '},
            },
          },
        }),
        ' ',
      );
      expect(
        archetypeKeyFromCard(<String, dynamic>{
          'extensions': <String, dynamic>{
            'airi': <String, dynamic>{
              'rwkv': <String, dynamic>{'archetype': 'HAPPY'},
            },
          },
        }),
        'HAPPY',
      );
      expect(
        archetypeKeyFromCard(<String, dynamic>{
          'extensions': <String, dynamic>{
            'airi': <String, dynamic>{
              'rwkv': <String, dynamic>{'archetype': ' happy '},
            },
          },
        }),
        ' happy ',
      );
      expect(
        archetypeKeyFromCard(<String, dynamic>{
          'extensions': <String, dynamic>{
            'airi': <String, dynamic>{
              'rwkv': <String, dynamic>{'archetype': '🙂'},
            },
          },
        }),
        '🙂',
      );
    });

    test('each invalid level falls through to a valid data-wrapped envelope', () {
      final card = <String, dynamic>{
        'extensions': 'bogus',
        'data': <String, dynamic>{
          'extensions': <String, dynamic>{
            'airi': <String, dynamic>{
              'rwkv': <String, dynamic>{'archetype': 'relaxed'},
            },
          },
        },
      };
      expect(archetypeKeyFromCard(card), 'relaxed');
    });

    test('empty-string bare value falls through to data envelope', () {
      final card = <String, dynamic>{
        'extensions': <String, dynamic>{
          'airi': <String, dynamic>{
            'rwkv': <String, dynamic>{'archetype': ''},
          },
        },
        'data': <String, dynamic>{
          'extensions': <String, dynamic>{
            'airi': <String, dynamic>{
              'rwkv': <String, dynamic>{'archetype': 'flustered'},
            },
          },
        },
      };
      expect(archetypeKeyFromCard(card), 'flustered');
    });

    test('non-map intermediate levels fail closed without throwing', () {
      for (final card in <Map<String, dynamic>?>[
        <String, dynamic>{'data': 'not a map'},
        <String, dynamic>{'extensions': 'not a map'},
        <String, dynamic>{
          'extensions': <String, dynamic>{'airi': 42},
        },
        <String, dynamic>{
          'extensions': <String, dynamic>{
            'airi': <String, dynamic>{'rwkv': <String>[]},
          },
        },
        <String, dynamic>{
          'extensions': <String, dynamic>{
            'airi': <String, dynamic>{'rwkv': <String, dynamic>{}},
          },
        },
      ]) {
        expect(archetypeKeyFromCard(card), isNull);
      }
    });

    test('non-string and empty archetype values rejected', () {
      for (final value in <Object?>[
        '',
        42,
        3.14,
        true,
        null,
        <String>[],
        <String, dynamic>{},
      ]) {
        expect(
          archetypeKeyFromCard(<String, dynamic>{
            'extensions': <String, dynamic>{
              'airi': <String, dynamic>{
                'rwkv': <String, dynamic>{'archetype': value},
              },
            },
          }),
          isNull,
          reason: 'value: $value',
        );
      }
    });

    test('Map with non-String keys is not accepted as a String map level', () {
      final card = <String, dynamic>{
        'extensions': <dynamic, dynamic>{
          'airi': <String, dynamic>{
            'rwkv': <String, dynamic>{'archetype': 'happy'},
          },
        },
      };
      expect(archetypeKeyFromCard(card), isNull);
    });
  });

  group('surfaceColorFor exact ARGB, dark and light identical', () {
    test('user keeps fixed subtle token for every key', () {
      final expected = AppTheme.subtle.withValues(alpha: 0.2);
      for (final key in <String?>[
        null,
        '',
        'happy',
        'HAPPY',
        'unknown',
        'surprised',
      ]) {
        expect(
          surfaceColorFor(archetypeKey: key, isUser: true),
          expected,
          reason: '$key',
        );
      }
    });

    test('assistant neutral variants equal opaque AppTheme.surface', () {
      for (final key in <String?>[null, '', ' ', 'HAPPY', 'nope']) {
        expect(
          surfaceColorFor(archetypeKey: key, isUser: false),
          AppTheme.surface,
          reason: '$key',
        );
      }
    });

    test('assistant known keys blend bg over surface, exact ARGB, opaque', () {
      Color c(int a, int v) => Color.fromARGB(
          a, (v >> 16) & 255, (v >> 8) & 255, v & 255);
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
      cases.forEach((key, bg) {
        final got = surfaceColorFor(archetypeKey: key, isUser: false);
        expect(got, Color.alphaBlend(bg, AppTheme.surface), reason: key);
        expect(got, isNot(AppTheme.surface), reason: key);
        // alpha-blend over opaque surface stays opaque
        expect((got.a * 255).round().clamp(0, 255), 255, reason: '$key opaque');
        seen.add(got);
      });
      expect(seen.length, cases.length);
    });

    test('surfaceColorFor identical under dark and light themes', () {
      for (final _ in <Brightness>[Brightness.dark, Brightness.light]) {
        // AppTheme.surface/subtle are compile-time constants; no Theme.of
        // consultation, so identical results under both brightnesses.
        expect(
          surfaceColorFor(archetypeKey: null, isUser: false),
          AppTheme.surface,
        );
        expect(
          surfaceColorFor(archetypeKey: 'angry', isUser: false),
          Color.alphaBlend(
            const Color.fromARGB(0x15, (0xf43f5e >> 16) & 255, (0xf43f5e >> 8) & 255, 0xf43f5e & 255),
            AppTheme.surface,
          ),
        );
        expect(
          surfaceColorFor(archetypeKey: 'happy', isUser: true),
          AppTheme.subtle.withValues(alpha: 0.2),
        );
      }
    });
  });

  group('bubbleDecorationFor exact ARGB, dark and light identical', () {
    test('each known key: exact ARGB color/border/glow, width 2, blur 15', () {
      final cases = <String, (int, int, int)>{
        'happy': (0x8010B981, 0x1510B981, 0x3010B981),
        'sad': (0x803B82F6, 0x153B82F6, 0x303B82F6),
        'angry': (0x80F43F5E, 0x15F43F5E, 0x30F43F5E),
        'surprised': (0x90A855F7, 0x20A855F7, 0x40A855F7),
        'thinking': (0x80F59E0B, 0x10F59E0B, 0x20F59E0B),
        'flustered': (0x80F472B6, 0x15F472B6, 0x30F472B6),
        'relaxed': (0x8014B8A6, 0x1514B8A6, 0x3014B8A6),
      };
      final decs = <String, BoxDecoration>{};
      cases.forEach((key, v) {
        final d = bubbleDecorationFor(archetypeKey: key, isUser: false);
        decs[key] = d;
        expect(d.color, Color(v.$2), reason: '$key bg');
        expect(d.border, Border.all(color: Color(v.$1), width: 2),
            reason: '$key border');
        expect(d.boxShadow, <BoxShadow>[
          BoxShadow(color: Color(v.$3), blurRadius: 15),
        ], reason: '$key glow');
        expect((d.border! as Border).top.width, 2.0);
        expect(d.boxShadow!.single.blurRadius, 15.0);
      });
      // pairwise distinct decorations
      expect(decs.values.toSet().length, cases.length);
    });

    test('case/whitespace near-miss keys are fully neutral assistant decorations', () {
      for (final key in <String?>[
        null,
        '',
        'Happy',
        'HAPPY',
        ' happy',
        'happy ',
        'sadness',
      ]) {
        final d = bubbleDecorationFor(archetypeKey: key, isUser: false);
        expect(d, const BoxDecoration(), reason: '$key');
        expect(d.color, isNull);
        expect(d.border, isNull);
        expect(d.boxShadow, isNull);
      }
    });

    test('user decoration identical for null/known/unknown; no border/shadow', () {
      final expected = BoxDecoration(color: AppTheme.subtle.withValues(alpha: 0.2));
      for (final key in <String?>[null, '', 'happy', 'unknown', 'HAPPY']) {
        final d = bubbleDecorationFor(archetypeKey: key, isUser: true);
        expect(d, expected, reason: '$key');
        expect(d.border, isNull);
        expect(d.boxShadow, isNull);
        expect((d.color!.a * 255).round().clamp(0, 255), 51);
      }
    });

    test('decoration identical under dark and light themes', () {
      for (final _ in <Brightness>[Brightness.dark, Brightness.light]) {
        final known = bubbleDecorationFor(archetypeKey: 'angry', isUser: false);
        expect(
          known.border,
          Border.all(color: const Color(0x80F43F5E), width: 2),
        );
        expect(known.color, const Color(0x15F43F5E));
        expect(known.boxShadow, <BoxShadow>[
          const BoxShadow(color: Color(0x30F43F5E), blurRadius: 15),
        ]);

        final neutral = bubbleDecorationFor(archetypeKey: null, isUser: false);
        expect(neutral, const BoxDecoration());

        final user = bubbleDecorationFor(archetypeKey: 'happy', isUser: true);
        expect(user, BoxDecoration(color: AppTheme.subtle.withValues(alpha: 0.2)));
      }
    });
  });

  group('ArchetypeStyledBubble widget, dark and light identical', () {
    Future<BoxDecoration> pumpBubble(
      WidgetTester tester,
      String? key,
      bool isUser,
      String label,
    ) async {
      await tester.pumpWidget(MaterialApp(
        home: ArchetypeStyledBubble(
          archetypeKey: key,
          isUser: isUser,
          child: Text(label),
        ),
      ));
      expect(find.text(label), findsOneWidget);
      return tester.widget<DecoratedBox>(
        find.byKey(const Key('archetype-styled-bubble')),
      ).decoration as BoxDecoration;
    }

    testWidgets('renders child and exposes constructor fields', (tester) async {
      const w = ArchetypeStyledBubble(
        archetypeKey: 'angry',
        isUser: false,
        child: Text('hi'),
      );
      expect(w.archetypeKey, 'angry');
      expect(w.isUser, isFalse);
      await tester.pumpWidget(const MaterialApp(home: w));
      expect(find.text('hi'), findsOneWidget);
      expect(find.byType(ArchetypeStyledBubble), findsOneWidget);
    });

    testWidgets('user bubble: fixed color, no border/shadow regardless of key', (
      tester,
    ) async {
      final d = await pumpBubble(tester, 'angry', true, 'mine');
      expect(d, BoxDecoration(color: AppTheme.subtle.withValues(alpha: 0.2)));
      expect(d.border, isNull);
      expect(d.boxShadow, isNull);
    });

    testWidgets('neutral assistant bubble: empty decoration, child still shown', (
      tester,
    ) async {
      for (final key in <String?>[null, 'unknown', 'HAPPY']) {
        final d = await pumpBubble(tester, key, false, 'plain-$key');
        expect(d, const BoxDecoration(), reason: '$key');
      }
    });

    testWidgets('two sibling bubbles keep independent decorations', (tester) async {
      await tester.pumpWidget(const MaterialApp(
        home: Column(
          children: <Widget>[

            ArchetypeStyledBubble(
              archetypeKey: 'happy',
              isUser: false,
              child: Text('a'),
            ),
            ArchetypeStyledBubble(
              archetypeKey: 'sad',
              isUser: false,
              child: Text('b'),
            ),
          ],
        ),
      ));
      final happy = tester.widget<DecoratedBox>(
        find.ancestor(
          of: find.text('a'),
          matching: find.byType(DecoratedBox),
        ).first,
      ).decoration as BoxDecoration;
      final sad = tester.widget<DecoratedBox>(
        find.ancestor(
          of: find.text('b'),
          matching: find.byType(DecoratedBox),
        ).first,
      ).decoration as BoxDecoration;
      expect(happy.color, const Color(0x1510B981));
      expect(sad.color, const Color(0x153B82F6));
      expect(happy, isNot(sad));
    });

    testWidgets('identical decoration under dark and light themes', (tester) async {
      for (final brightness in <Brightness>[Brightness.dark, Brightness.light]) {
        final app = MaterialApp(
          themeMode: ThemeMode.light,
          theme: ThemeData(brightness: brightness),
          home: const ArchetypeStyledBubble(
            archetypeKey: 'surprised',
            isUser: false,
            child: Text('theme-check'),
          ),
        );
        await tester.pumpWidget(app);
        final d = tester.widget<DecoratedBox>(
          find.byKey(const Key('archetype-styled-bubble')),
        ).decoration as BoxDecoration;
        expect(d.border, Border.all(color: const Color(0x90A855F7), width: 2));
        expect(d.color, const Color(0x20A855F7));
        expect(d.boxShadow, <BoxShadow>[
          const BoxShadow(color: Color(0x40A855F7), blurRadius: 15),
        ]);
      }
    });
  });
}
