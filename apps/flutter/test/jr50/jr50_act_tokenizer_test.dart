// SPDX-License-Identifier: MIT

import 'package:anima_control/features/stage/act_marker_parser.dart';
import 'package:flutter_test/flutter_test.dart';

List<ActStreamToken> parse(String text) =>
    ActMarkerTokenizer().feed(text, isFinal: true);

List<Object?> describe(ActStreamToken token) => switch (token) {
  ActLiteralText() => ['text', token.text],
  ActCueCommand() => [
    'cue', token.kind, token.tag, token.actorId, token.intensity, token.durationMs
  ],
  ActDelayCommand() => ['delay', token.duration.inMilliseconds],
  ActActorSwitch() => ['actor', token.actorId],
  ActStickerCommand() => [
    'sticker', token.id, token.surface, token.weight, token.pos
  ],
};

List<Object?> parseDescribed(String text) =>
    parse(text).map(describe).toList();

List<ActStreamToken> splitFeed(List<String> chunks) {
  final tokenizer = ActMarkerTokenizer();
  final tokens = <ActStreamToken>[];
  for (final chunk in chunks) {
    tokens.addAll(tokenizer.feed(chunk));
  }
  tokens.addAll(tokenizer.finish());
  return tokens;
}

void main() {
  group('ACT tokenizer', () {
    test('JSON ACT marker emits cue command with expected fields', () {
      expect(
        parseDescribed('<|ACT:{"emotion":{"name":"happy","intensity":0.8,"duration":3}}|>'),
        [
          ['cue', 'emotion', 'happy', 'default', 0.8, 3000],
        ],
      );
    });

    test('short-form ACT marker parses multiple cues', () {
      expect(
        parseDescribed('<|ACT:emotion="sad",motion="wave",intensity="0.6",duration="2"|>'),
        [
          ['cue', 'emotion', 'sad', 'default', 0.6, 2000],
          ['cue', 'motion', 'wave', 'default', 0.6, 2000],
        ],
      );
    });

    test('aura key aliases to vfx kind', () {
      expect(
        parseDescribed('<|ACT:aura="glow"|>'),
        [
          ['cue', 'vfx', 'glow', 'default', 0.7, null],
        ],
      );
    });

    test('DELAY parses seconds, milliseconds, and caps at 10000ms', () {
      expect(
        parseDescribed('<|DELAY:0.5|>'),
        [['delay', 500]],
      );
      expect(
        parseDescribed('<|DELAY:250|>'),
        [['delay', 250]],
      );
      expect(
        parseDescribed('<|DELAY:99999|>'),
        [['delay', 10000]],
      );
    });

    test('ACTOR marker emits actor switch command', () {
      expect(
        parseDescribed('<|ACTOR:hero_1|>'),
        [['actor', 'hero_1']],
      );
    });

    test('STICKER clamps weight into [0.1, 1.0]', () {
      expect(
        parseDescribed('<|STICKER:{"id":"star","weight":5.0,"pos":"center"}|>'),
        [
          ['sticker', 'star', 'chat', 1.0, 'center'],
        ],
      );
      expect(
        parseDescribed('<|STICKER:{"id":"dim","weight":0.02,"pos":"topLeft"}|>'),
        [
          ['sticker', 'dim', 'chat', 0.1, 'topLeft'],
        ],
      );
    });

    test('markers split across feed chunks parse identically to unsplit input', () {
      final unsplit = parseDescribed(
        '<|ACT:emotion="happy"|><|DELAY:1|><|ACTOR:hero_1|>',
      );
      final split = splitFeed([
        '<|ACT:emotion="h',
        'appy"|>',
        '<|DELAY:1|>',
        '<|ACTOR:hero_1|>',
      ]).map(describe).toList();
      expect(split, unsplit);
    });

    test('unclosed partial marker emits nothing across feed and finish', () {
      final tokenizer = ActMarkerTokenizer();
      final partial = tokenizer.feed('<|ACT:emotion="happy"');
      expect(partial, isEmpty);
      final completed = tokenizer.finish();
      expect(completed, isEmpty);
    });
  });
}
