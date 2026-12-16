// Deterministic unit tests for the custom replacement-rule engine in
// `lib/speech/ust_transform.dart` (public API: `applyUstTransform`,
// `UstOptions`, `UstReplacementRule`, `UstReplacementRuleType`).
import 'package:anima_control/speech/ust_transform.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  group('applyUstTransform custom replacement rules', () {
    test('1. empty text returns empty text cleanly', () {
      expect(applyUstTransform(''), isEmpty);
      expect(applyUstTransform('', const UstOptions()), '');
      expect(
        applyUstTransform('', const UstOptions(
          customReplacements: <UstReplacementRule>[
            UstReplacementRule(pattern: 'a', replacement: 'b'),
          ],
        )),
        '',
      );
    });

    test('2. literal replacement rule substitutes matching substring in rule order', () {
      const options = UstOptions(customReplacements: <UstReplacementRule>[
        UstReplacementRule(pattern: 'quick', replacement: 'slow'),
        UstReplacementRule(pattern: 'fox', replacement: 'dog'),
      ]);

      expect(
        applyUstTransform('the quick fox jumps', options),
        'the slow dog jumps',
      );
    });

    test('3. regex replacement rule applies capture/pattern replacement correctly', () {
      // The JS `/…/g` form makes the rule global; without it only the first
      // match is replaced.
      const options = UstOptions(customReplacements: <UstReplacementRule>[
        UstReplacementRule(
          type: UstReplacementRuleType.regex,
          pattern: r'/cat(s)?/g',
          replacement: r'dog$1',
        ),
      ]);

      expect(
        applyUstTransform('cat and cats', options),
        'dog and dogs',
      );
    });

    // NOTE: the shipped `UstReplacementRule` has no per-rule `enabled` field, so
    // the rule-disabling switch is the documented options-level one: a disabled
    // options instance is an exact passthrough and never runs its rules.
    test('4. disabled rule is skipped (UstOptions.enabled = false)', () {
      const disabled = UstOptions(
        enabled: false,
        customReplacements: <UstReplacementRule>[
          UstReplacementRule(pattern: 'quick', replacement: 'slow'),
        ],
      );

      expect(applyUstTransform('the quick fox', disabled), 'the quick fox');
      expect(applyUstTransform('the quick fox'), 'the quick fox');
    });

    test('5. invalid regex pattern does not crash transformation (fails safe)', () {
      const options = UstOptions(customReplacements: <UstReplacementRule>[
        UstReplacementRule(
          type: UstReplacementRuleType.regex,
          pattern: '(',
          replacement: 'X',
        ),
        UstReplacementRule(pattern: 'a', replacement: 'b'),
      ]);

      // The malformed pattern is skipped, not fatal, and the rules after it
      // still run.
      expect(applyUstTransform('aa', options), 'bb');
      // A lone invalid rule leaves the text untouched.
      expect(
        applyUstTransform('aa', const UstOptions(customReplacements: <
            UstReplacementRule>[
          UstReplacementRule(
            type: UstReplacementRuleType.regex,
            pattern: '(',
            replacement: 'X',
          ),
        ])),
        'aa',
      );
    });

    test('6. multiple chained rules apply sequentially in deterministic order', () {
      const options = UstOptions(customReplacements: <UstReplacementRule>[
        UstReplacementRule(pattern: 'x', replacement: 'y'),
        UstReplacementRule(pattern: 'y', replacement: 'z'),
        UstReplacementRule(pattern: 'z', replacement: 'w'),
      ]);

      // Each rule runs once over the whole text, in order: x->y, then every y
      // (including the one just written) becomes z, then every z becomes w.
      expect(applyUstTransform('x', options), 'w');
      expect(applyUstTransform('xyz', options), 'www');
    });
  });
}