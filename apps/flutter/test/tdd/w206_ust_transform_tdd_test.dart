// SPDX-License-Identifier: MIT
// TDD coverage for ust_transform branches: link mute/raw, legacy
// flatten/custom (+ strip chars), custom brackets, stripSymbols,
// and JS-style $ backreference expansion edge cases.

import 'package:anima_control/speech/ust_transform.dart';
import 'package:flutter_test/flutter_test.dart';

Map<String, dynamic> _settingsWithUst(Map<String, dynamic> ust) =>
    <String, dynamic>{
      'activeProvider': 'prov',
      'voice': 'v1',
      'voiceProfiles': <Map<String, dynamic>>[
        <String, dynamic>{
          'id': 'p1',
          'name': 'P1',
          'baseVoice': 'v1',
          'baseProvider': 'prov',
          'ust': ust,
        },
      ],
    };

void main() {
  group('UstLinkMode.mute / raw', () {
    test('mute removes the whole markdown link, label included', () {
      const options = UstOptions(
        preserveMarkdownLinks: UstLinkMode.mute,
        tildeReplacement: null,
      );
      expect(
        applyUstTransform('see [label](https://x.test) now', options),
        'see now',
      );
      expect(
        applyUstTransform('[only](https://x.test)', options),
        '',
      );
    });

    test('raw keeps the markdown link syntax verbatim', () {
      // Configuring asterisks makes every unconfigured bracket pass
      // through (anyBracketConfigured), so [ ] and ( ) survive too.
      const options = UstOptions(
        asterisks: UstBracketAction.passThrough,
        preserveMarkdownLinks: UstLinkMode.raw,
        tildeReplacement: null,
      );
      expect(
        applyUstTransform('[label](https://x.test/p) hello', options),
        '[label](https://x.test/p) hello',
      );
    });

    test('mute and raw differ from extractText on the same input', () {
      const input = 'a [lbl](https://x.test) b';
      const base = UstOptions(
        asterisks: UstBracketAction.passThrough,
        tildeReplacement: null,
      );
      expect(
        applyUstTransform(input, base),
        'a lbl b',
      );
      expect(
        applyUstTransform(
            input,
            const UstOptions(
              asterisks: UstBracketAction.passThrough,
              tildeReplacement: null,
              preserveMarkdownLinks: UstLinkMode.mute,
            )),
        'a b',
      );
      expect(
        applyUstTransform(
            input,
            const UstOptions(
              asterisks: UstBracketAction.passThrough,
              tildeReplacement: null,
              preserveMarkdownLinks: UstLinkMode.raw,
            )),
        input,
      );
    });

    test('fromSpeechSettings parses mute and raw link modes', () {
      final mute = UstOptions.fromSpeechSettings(_settingsWithUst(
        <String, dynamic>{
          'enabled': true,
          'preserveMarkdownLinks': 'mute',
        },
      ));
      expect(mute.preserveMarkdownLinks, UstLinkMode.mute);

      final raw = UstOptions.fromSpeechSettings(_settingsWithUst(
        <String, dynamic>{
          'enabled': true,
          'preserveMarkdownLinks': 'raw',
          'asterisks': 'passThrough',
        },
      ));
      expect(raw.preserveMarkdownLinks, UstLinkMode.raw);
      // passThrough on one bracket makes the others pass through too,
      // so the raw link (brackets included) survives verbatim.
      expect(applyUstTransform('x [l](https://y) z', raw),
          'x [l](https://y) z');
    });
  });

  group('legacy mode resolution', () {
    const bracketed = '*hi* [there] (you) <pal>';

    test('legacy flatten strips delimiters but keeps content everywhere', () {
      const options = UstOptions(
        legacyMode: UstLegacyMode.flatten,
        stripHtml: false,
        tildeReplacement: null,
      );
      expect(applyUstTransform(bracketed, options), 'hi there you pal');
    });

    test('legacy custom passes brackets through when nothing configured', () {
      const options = UstOptions(
        legacyMode: UstLegacyMode.custom,
        stripHtml: false,
        tildeReplacement: null,
      );
      expect(applyUstTransform(bracketed, options), bracketed);
    });

    test('legacy custom strip chars remove every listed rune', () {
      const options = UstOptions(
        legacyMode: UstLegacyMode.custom,
        legacyCustomStripChars: '#%@§',
        tildeReplacement: null,
      );
      expect(
        applyUstTransform('keep*this #gone @all %done §end', options),
        'keep*this gone all done end',
      );
    });

    test('legacy custom with empty strip chars strips nothing extra', () {
      const options = UstOptions(
        legacyMode: UstLegacyMode.custom,
        legacyCustomStripChars: '',
        tildeReplacement: null,
      );
      expect(applyUstTransform('a#b @c', options), 'a#b @c');
    });

    test('non-custom legacy mode ignores legacyCustomStripChars', () {
      const options = UstOptions(
        legacyMode: UstLegacyMode.flatten,
        legacyCustomStripChars: '#',
        tildeReplacement: null,
      );
      // Flatten removes delimiters; '#' must survive because the strip
      // loop only runs in custom mode.
      expect(applyUstTransform('*a#b*', options), 'a#b');
    });

    test('fromSpeechSettings parses flatten/custom modes and strip chars', () {
      final flatten = UstOptions.fromSpeechSettings(_settingsWithUst(
        <String, dynamic>{'enabled': true, 'mode': 'flatten'},
      ));
      expect(flatten.legacyMode, UstLegacyMode.flatten);

      final custom = UstOptions.fromSpeechSettings(_settingsWithUst(
        <String, dynamic>{
          'enabled': true,
          'mode': 'custom',
          'customStripChars': '#%@',
        },
      ));
      expect(custom.legacyMode, UstLegacyMode.custom);
      expect(custom.legacyCustomStripChars, '#%@');
    });
  });

  group('custom brackets', () {
    UstOptions opts(UstBracketAction action) => UstOptions(
          customBracketEnabled: true,
          customBracketStart: '{',
          customBracketEnd: '}',
          customBracketAction: action,
          tildeReplacement: null,
        );

    test('mute removes custom-bracketed spans', () {
      expect(
        applyUstTransform('keep {gone} end', opts(UstBracketAction.mute)),
        'keep end',
      );
    });

    test('flatten keeps content, token wraps it as an orchestration token', () {
      expect(
        applyUstTransform(
            'say {softly} now', opts(UstBracketAction.flatten)),
        'say softly now',
      );
      expect(
        applyUstTransform('say {softly} now', opts(UstBracketAction.token)),
        'say <|softly|> now',
      );
    });

    test('passThrough and ignore leave custom brackets untouched', () {
      // _processBracket early-returns for passThrough/ignore, so the
      // switch cases at the tail are unreachable; this is the closest
      // reachable behavior through the public API.
      expect(
        applyUstTransform(
            'say {softly} now', opts(UstBracketAction.passThrough)),
        'say {softly} now',
      );
      expect(
        applyUstTransform('say {softly} now', opts(UstBracketAction.ignore)),
        'say {softly} now',
      );
    });

    test('disabled custom bracket does nothing even with mute action', () {
      const options = UstOptions(
        customBracketEnabled: false,
        customBracketStart: '{',
        customBracketEnd: '}',
        customBracketAction: UstBracketAction.mute,
        tildeReplacement: null,
      );
      expect(applyUstTransform('say {softly} now', options),
          'say {softly} now');
    });

    test('empty custom delimiters are a no-op', () {
      const options = UstOptions(
        customBracketEnabled: true,
        customBracketStart: '',
        customBracketEnd: '',
        customBracketAction: UstBracketAction.mute,
        tildeReplacement: null,
      );
      expect(applyUstTransform('say {softly} now', options),
          'say {softly} now');
    });

    test('per-bracket passThrough and ignore preserve delimiters', () {
      const options = UstOptions(
        asterisks: UstBracketAction.ignore,
        squareBrackets: UstBracketAction.passThrough,
        parentheses: UstBracketAction.ignore,
        angleBrackets: UstBracketAction.passThrough,
        stripHtml: false,
        tildeReplacement: null,
      );
      expect(
        applyUstTransform('*a* [b] (c) <d>', options),
        '*a* [b] (c) <d>',
      );
    });

    test('fromSpeechSettings parses custom bracket fields', () {
      final parsed = UstOptions.fromSpeechSettings(_settingsWithUst(
        <String, dynamic>{
          'enabled': true,
          'customBracketEnabled': true,
          'customBracketStart': '{',
          'customBracketEnd': '}',
          'customBracketAction': 'flatten',
        },
      ));
      expect(parsed.customBracketEnabled, isTrue);
      expect(parsed.customBracketStart, '{');
      expect(parsed.customBracketEnd, '}');
      expect(parsed.customBracketAction, UstBracketAction.flatten);
      expect(applyUstTransform('say {softly} now', parsed),
          'say softly now');
    });
  });

  group('stripSymbols', () {
    test('removes symbols but keeps letters, digits and spoken punctuation', () {
      const options = UstOptions(
        stripSymbols: true,
        stripEmojis: false,
        tildeReplacement: null,
      );
      expect(
        applyUstTransform('café \$5 @50% off; don\'t pay #now!', options),
        'café 5 50 off; don\'t pay now!',
      );
    });

    test('disabled by default: symbols survive', () {
      const options = UstOptions(
        stripEmojis: false,
        tildeReplacement: null,
      );
      expect(
        applyUstTransform('pay \$5 @ 50% #now', options),
        'pay \$5 @ 50% #now',
      );
    });

    test('fromSpeechSettings parses stripSymbols', () {
      final parsed = UstOptions.fromSpeechSettings(_settingsWithUst(
        <String, dynamic>{'enabled': true, 'stripSymbols': true},
      ));
      expect(parsed.stripSymbols, isTrue);
      expect(applyUstTransform('a @b #c', parsed), 'a b c');
    });
  });

  group('replacement backreferences', () {
    test('\$0 and non-digit \$ stay literal; missing group expands empty', () {
      const options = UstOptions(
        tildeReplacement: null,
        customReplacements: <UstReplacementRule>[
          UstReplacementRule(pattern: 'ab', replacement: r'$0-$x-$9-end'),
        ],
      );
      // $0 -> literal "$0", $x -> literal "$x", $9 -> '' (no groups).
      expect(applyUstTransform('ab cd', options), r'$0-$x--end cd');
    });

    test('two-digit backreference prefers group 12 over group 1 + "2"', () {
      const options = UstOptions(
        tildeReplacement: null,
        customReplacements: <UstReplacementRule>[
          UstReplacementRule(
            type: UstReplacementRuleType.regex,
            pattern: '(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)(k)(l)',
            replacement: r'$12|$11|$1|$1x|$$',
          ),
        ],
      );
      expect(
        applyUstTransform('abcdefghijkl end', options),
        'l|k|a|ax|\$ end',
      );
    });

    test('out-of-range two-digit reference falls back to group 1 plus digit', () {
      const options = UstOptions(
        tildeReplacement: null,
        customReplacements: <UstReplacementRule>[
          UstReplacementRule(
            type: UstReplacementRuleType.regex,
            pattern: '(a)(b)',
            replacement: r'$19/$29/$3',
          ),
        ],
      );
      // $19: 19 > 2 groups, so group 1 ('a') + literal '9'.
      // $29: 29 > 2 groups, so group 2 ('b') + literal '9'.
      // $3: group 3 does not exist, expands to ''.
      expect(applyUstTransform('ab', options), 'a9/b9/');
    });

    test('single-digit reference at end of replacement still expands', () {
      const options = UstOptions(
        tildeReplacement: null,
        customReplacements: <UstReplacementRule>[
          UstReplacementRule(
            type: UstReplacementRuleType.regex,
            pattern: '(x)(y)',
            replacement: r'[$2][$1]',
          ),
        ],
      );
      expect(applyUstTransform('xy', options), '[y][x]');
    });
  });
}
