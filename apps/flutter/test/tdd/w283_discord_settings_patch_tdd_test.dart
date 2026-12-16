// SPDX-License-Identifier: MIT
import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/features/modules/discord_settings_patch.dart';

Map<String, dynamic> baseView() => <String, dynamic>{
  'enabled': true,
  'hasToken': true,
  'ownerUsername': 'alice',
  'ownerUserId': '12345',
  'executionMode': 'local',
  'chatMode': 'followup',
  'voiceMode': 'puppet',
  'voiceCall': 'off',
};

Map<String, dynamic> expectedBase() => <String, dynamic>{
  'enabled': true,
  'ownerUsername': 'alice',
  'ownerUserId': '12345',
  'executionMode': 'local',
  'chatMode': 'followup',
  'voiceMode': 'puppet',
  'voiceCall': 'off',
};

void main() {
  group('discordChoiceValues constants', () {
    test('exact keys and value lists, in order', () {
      expect(discordChoiceValues.keys.toList(),
          ['executionMode', 'chatMode', 'voiceMode', 'voiceCall']);
      expect(discordChoiceValues, {
        'executionMode': ['local', 'remote'],
        'chatMode': ['followup', 'steer', 'collect'],
        'voiceMode': ['puppet', 'voicenote', 'none'],
        'voiceCall': ['classic', 'gemini', 'off'],
      });
    });
    test('every listed choice is accepted verbatim', () {
      for (final e in discordChoiceValues.entries) {
        for (final v in e.value) {
          expect(buildDiscordPatch({e.key: v}), {e.key: v}, reason: '$e=$v');
        }
      }
    });
  });

  group('basic carry-through and secret stripping', () {
    test('masked view: hasToken dropped, rest exact', () {
      expect(buildDiscordPatch(baseView()), expectedBase());
    });
    test('empty view and empty edits -> empty patch', () {
      expect(buildDiscordPatch({}), <String, dynamic>{});
      expect(buildDiscordPatch({}, edits: {}), <String, dynamic>{});
    });
    test('token in masked view dropped', () {
      expect(buildDiscordPatch({...baseView(), 'token': 'SECRET'}),
          expectedBase());
    });
    test('token and hasToken only in edits dropped, nothing else added', () {
      expect(
        buildDiscordPatch(baseView(), edits: {'token': 'X', 'hasToken': false}),
        expectedBase(),
      );
    });
    test('hasToken false also dropped (not carried as false)', () {
      expect(buildDiscordPatch({'hasToken': false}), <String, dynamic>{});
    });
    test('unknown/future keys round-trip incl nested map and list', () {
      final v = {
        ...baseView(),
        'futureFlag': 42,
        'nested': {'a': 1},
        'list': [1, 'two', true],
      };
      expect(buildDiscordPatch(v), {...expectedBase(),
        'futureFlag': 42, 'nested': {'a': 1}, 'list': [1, 'two', true]});
    });
    test('booleans numbers null carried for non-enum keys', () {
      expect(buildDiscordPatch({'a': false, 'b': 0, 'c': 3.5, 'd': null, 'e': ''}),
          {'a': false, 'b': 0, 'c': 3.5, 'd': null, 'e': ''});
    });
  });

  group('typedToken', () {
    test('non-blank typedToken emitted only token', () {
      expect(buildDiscordPatch(baseView(), typedToken: 'abc123'),
          {...expectedBase(), 'token': 'abc123'});
    });
    test('typedToken with surrounding whitespace emitted verbatim', () {
      // Prod checks trim().isNotEmpty but stores untrimmed value.
      expect(buildDiscordPatch({}, typedToken: '  tok  '), {'token': '  tok  '});
    });
    test('empty typedToken omitted', () {
      expect(buildDiscordPatch(baseView(), typedToken: ''), expectedBase());
    });
    test('blank whitespace typedToken omitted (space tab newline)', () {
      for (final s in [' ', '   ', '\t', '\n', ' \t\n ']) {
        expect(buildDiscordPatch(baseView(), typedToken: s), expectedBase(),
            reason: s.codeUnits.toString());
      }
    });
    test('null typedToken omitted', () {
      expect(buildDiscordPatch(baseView()), expectedBase());
    });
    test('typedToken overrides token present in view/edits', () {
      expect(
        buildDiscordPatch({...baseView(), 'token': 'old'},
            edits: {'token': 'editval'}, typedToken: 'new'),
        {...expectedBase(), 'token': 'new'},
      );
    });
    test('blank typedToken does not resurrect view token', () {
      expect(buildDiscordPatch({...baseView(), 'token': 'old'}, typedToken: ' '),
          expectedBase());
    });
  });

  group('enum validation', () {
    test('all four enums valid alternatives pass', () {
      expect(
        buildDiscordPatch(baseView(), edits: {
          'executionMode': 'remote', 'chatMode': 'steer',
          'voiceMode': 'none', 'voiceCall': 'gemini'}),
        {...expectedBase(), 'executionMode': 'remote', 'chatMode': 'steer',
          'voiceMode': 'none', 'voiceCall': 'gemini'},
      );
      expect(buildDiscordPatch(baseView(), edits: {
        'chatMode': 'collect', 'voiceMode': 'voicenote', 'voiceCall': 'classic'}),
        {...expectedBase(), 'chatMode': 'collect', 'voiceMode': 'voicenote',
          'voiceCall': 'classic'});
    });
    test('unknown enum value in view dropped, other keys kept', () {
      for (final k in discordChoiceValues.keys) {
        final r = buildDiscordPatch({...baseView(), k: 'bogus'});
        expect(r.containsKey(k), isFalse, reason: k);
        expect(r.length, expectedBase().length - 1, reason: k);
      }
    });
    test('invalid edit enum drops key entirely (does not fall back to view)', () {
      expect(buildDiscordPatch(baseView(), edits: {'chatMode': 'nope'}),
          expectedBase()..remove('chatMode'));
    });
    test('enum values are case/whitespace sensitive', () {
      for (final v in ['LOCAL', 'Local', ' local', 'local ', '']) {
        expect(buildDiscordPatch({'executionMode': v}), <String, dynamic>{},
            reason: v);
      }
    });
    test('cross-field enum value rejected (remote as chatMode)', () {
      expect(buildDiscordPatch({'chatMode': 'remote'}), <String, dynamic>{});
      expect(buildDiscordPatch({'executionMode': 'steer'}), <String, dynamic>{});
    });
    test('non-string enum values dropped: num bool null list map', () {
      for (final v in [1, 0, true, false, null, ['local'], {'x': 1}]) {
        expect(buildDiscordPatch({'voiceCall': v}), <String, dynamic>{},
            reason: '$v');
      }
    });
    test('non-string edit enum also drops valid view value', () {
      expect(buildDiscordPatch(baseView(), edits: {'voiceMode': 3}),
          expectedBase()..remove('voiceMode'));
    });
  });

  group('merge, purity, idempotence', () {
    test('edits override view for ordinary keys', () {
      expect(buildDiscordPatch(baseView(), edits: {'ownerUsername': 'bob', 'enabled': false}),
          {...expectedBase(), 'ownerUsername': 'bob', 'enabled': false});
    });
    test('edit can add new key not in view', () {
      expect(buildDiscordPatch(baseView(), edits: {'newKey': 7}),
          {...expectedBase(), 'newKey': 7});
    });
    test('edit with null overrides non-enum view value and is carried', () {
      expect(buildDiscordPatch(baseView(), edits: {'ownerUsername': null}),
          {...expectedBase(), 'ownerUsername': null});
    });
    test('inputs not mutated', () {
      final view = baseView();
      final edits = {'chatMode': 'steer', 'token': 'x'};
      final viewCopy = Map.of(view), editsCopy = Map.of(edits);
      buildDiscordPatch(view, edits: edits, typedToken: 'tok');
      expect(view, viewCopy);
      expect(edits, editsCopy);
    });
    test('return is a fresh map (mutating result does not affect input)', () {
      final view = baseView();
      final r = buildDiscordPatch(view);
      r['enabled'] = false;
      expect(view['enabled'], true);
    });
    test('idempotent for token-free patch', () {
      final p = buildDiscordPatch(baseView(), edits: {'chatMode': 'collect'});
      expect(buildDiscordPatch(p), p);
      expect(buildDiscordPatch(buildDiscordPatch(p)), p);
    });
    test('second pass drops token from a patch that had typedToken', () {
      final p = buildDiscordPatch(baseView(), typedToken: 'tok');
      expect(p['token'], 'tok');
      expect(buildDiscordPatch(p), expectedBase());
    });
    test('secret-free: no token string leaks via view/edits keys', () {
      final r = buildDiscordPatch({...baseView(), 'token': 'SECRET'},
          edits: {'token': 'SECRET2', 'hasToken': true});
      expect(r.containsKey('token'), isFalse);
      expect(r.values, isNot(contains('SECRET')));
      expect(r.values, isNot(contains('SECRET2')));
    });
    test('deterministic repeated calls equal', () {
      expect(buildDiscordPatch(baseView(), typedToken: 't'),
          buildDiscordPatch(baseView(), typedToken: 't'));
    });
  });
}
