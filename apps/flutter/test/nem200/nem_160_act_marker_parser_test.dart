// SPDX-License-Identifier: MIT
import 'dart:async';

import 'package:anima_control/features/stage/act_marker_parser.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  group('ActMarkerTokenizer malformed markers', () {
    test('unterminated angle marker is dropped, preceding text kept literal', () {
      final tokens = ActMarkerTokenizer().feed('say <|ACT:emotion.happy');
      expect(tokens, [isA<ActLiteralText>()]);
      expect((tokens.first as ActLiteralText).text, 'say ');
    });

    test('unknown header produces only the preceding literal', () {
      final tokens = ActMarkerTokenizer().feed('say <|FOO:bar|>');
      expect(tokens, [isA<ActLiteralText>()]);
      expect((tokens.first as ActLiteralText).text, 'say ');
    });

    test('empty ACT body produces no tokens', () {
      expect(ActMarkerTokenizer().feed('<|ACT:|>'), isEmpty);
    });

    test('ACTOR tag longer than 32 units is rejected', () {
      expect(
        ActMarkerTokenizer().feed('<|ACTOR:${'a' * 33}|>'),
        isEmpty,
      );
    });

    test('DELAY non-numeric body produces no token', () {
      expect(ActMarkerTokenizer().feed('<|DELAY:abc|>'), isEmpty);
    });

    test('STICKER id containing a dot is rejected by safe tag', () {
      expect(ActMarkerTokenizer().feed('<|STICKER:id.badge|>'), isEmpty);
    });

    test('marker over 1024 units is dropped', () {
      expect(
        ActMarkerTokenizer().feed('<|ACT:${'x' * 2000}|>'),
        isEmpty,
      );
    });

    test('unfinished final marker is dropped and the literal is flushed', () {
      final tokenizer = ActMarkerTokenizer();
      final first = tokenizer.feed('say <|ACT:emotion.happy');
      final second = tokenizer.finish();
      expect([...first, ...second], [isA<ActLiteralText>()]);
      expect(([...first, ...second].first as ActLiteralText).text, 'say ');
    });
  });

  group('ActMarkerTokenizer valid cue extraction', () {
    test('JSON emotion cue is parsed with default intensity', () {
      final tokens = ActMarkerTokenizer().feed('<|ACT:{"emotion":"happy"}|>');
      expect(tokens, [isA<ActCueCommand>()]);
      final cue = tokens.first as ActCueCommand;
      expect(cue.kind, 'emotion');
      expect(cue.tag, 'happy');
      expect(cue.intensity, 1.0);
    });

    test('short attribute emotion=happy is parsed', () {
      final tokens = ActMarkerTokenizer().feed('<|ACT:emotion=happy|>');
      expect(tokens, [isA<ActCueCommand>()]);
      final cue = tokens.first as ActCueCommand;
      expect(cue.kind, 'emotion');
      expect(cue.tag, 'happy');
      expect(cue.intensity, 0.7);
    });

    test('DELAY 1.5 seconds clamps to 1500 ms', () {
      final tokens = ActMarkerTokenizer().feed('<|DELAY:1.5|>');
      expect(tokens, [isA<ActDelayCommand>()]);
      expect((tokens.first as ActDelayCommand).duration.inMilliseconds, 1500);
    });

    test('STICKER JSON id is parsed with defaults', () {
      final tokens = ActMarkerTokenizer().feed('<|STICKER:{"id":"badge"}|>');
      expect(tokens, [isA<ActStickerCommand>()]);
      final sticker = tokens.first as ActStickerCommand;
      expect(sticker.id, 'badge');
      expect(sticker.surface, 'chat');
      expect(sticker.weight, 0.5);
      expect(sticker.pos, 'random');
    });
  });

  group('ActMarkerTokenizer nested and adjacent tags', () {
    test('two valid cues separated by literal text keep order', () {
      final tokens = ActMarkerTokenizer().feed(
        '<|ACT:emotion=happy|>hi<|ACT:emotion=sad|>',
      );
      expect(tokens, hasLength(3));
      expect((tokens[0] as ActCueCommand).tag, 'happy');
      expect((tokens[1] as ActLiteralText).text, 'hi');
      expect((tokens[2] as ActCueCommand).tag, 'sad');
    });

    test('actor switch then cue carries the persisted actor id', () {
      final tokens = ActMarkerTokenizer().feed(
        '<|ACTOR:anna|><|ACT:emotion=happy|>',
      );
      expect(tokens, hasLength(2));
      expect((tokens[0] as ActActorSwitch).actorId, 'anna');
      final cue = tokens[1] as ActCueCommand;
      expect(cue.tag, 'happy');
      expect(cue.actorId, 'anna');
    });
  });

  group('ActMarkerTokenizer unicode and emoji', () {
    test('emoji literal text passes through verbatim', () {
      final tokens = ActMarkerTokenizer().feed('hi 😀🎉 there');
      expect(tokens, [isA<ActLiteralText>()]);
      expect((tokens.first as ActLiteralText).text, 'hi 😀🎉 there');
    });

    test('trailing high surrogate is buffered across feed calls', () {
      final tokenizer = ActMarkerTokenizer();
      final part1 = tokenizer.feed('a\uD83D');
      expect(part1, [isA<ActLiteralText>()]);
      expect((part1.first as ActLiteralText).text, 'a');
      final part2 = tokenizer.feed('\uDE00b');
      expect(part2, [isA<ActLiteralText>()]);
      expect((part2.first as ActLiteralText).text, '😀b');
    });
  });

  group('ActMarkerTokenizer empty strings', () {
    test('empty input produces no tokens', () {
      expect(ActMarkerTokenizer().feed(''), isEmpty);
    });

    test('whitespace-only input is a single literal', () {
      final tokens = ActMarkerTokenizer().feed('   ');
      expect(tokens, [isA<ActLiteralText>()]);
      expect((tokens.first as ActLiteralText).text, '   ');
    });

    test('finish after feed emits nothing new because literal already flushed', () {
      final tokenizer = ActMarkerTokenizer();
      expect(tokenizer.feed('hello'), [isA<ActLiteralText>()]);
      expect(tokenizer.finish(), isEmpty);
    });
  });

  group('ActMarkerTokenizer strip vs extract edge cases', () {
    test('cues are extracted and never remain in literal text', () {
      final tokens = ActMarkerTokenizer().feed(
        'x<|ACT:emotion=happy|>y<|ACT:motion=nod|>z',
      );
      final literals = tokens.whereType<ActLiteralText>().map((t) => t.text);
      expect(literals, ['x', 'y', 'z']);
      final cues = tokens.whereType<ActCueCommand>().map((t) => t.tag);
      expect(cues, ['happy', 'nod']);
    });

    test('literal angle brackets that do not close stay literal', () {
      final tokens = ActMarkerTokenizer().feed('a < b > c');
      expect(tokens, [isA<ActLiteralText>()]);
      expect((tokens.first as ActLiteralText).text, 'a < b > c');
    });

    test('escaped close delimiter normalizes to literal |>', () {
      final tokens = ActMarkerTokenizer().feed("{'|'}>");
      expect(tokens, [isA<ActLiteralText>()]);
      expect((tokens.first as ActLiteralText).text, '|>');
    });
  });

  group('ActActionDispatcher dispatch edge cases', () {
    test('dispatch with no handlers completes without error', () async {
      final dispatcher = ActActionDispatcher();
      await dispatcher.dispatch([
        const ActLiteralText('hi'),
        const ActCueCommand(kind: 'emotion', tag: 'happy'),
      ]);
    });

    test('dispatch preserves token order through onText', () async {
      final collected = <String>[];
      final dispatcher = ActActionDispatcher(
        onText: (t) => collected.add(t.text),
      );
      await dispatcher.dispatch([
        const ActLiteralText('a'),
        const ActLiteralText('b'),
      ]);
      expect(collected, ['a', 'b']);
    });

    test('cancel releases a pending delay instead of waiting', () async {
      final delayDone = Completer<void>();
      final dispatcher = ActActionDispatcher(delay: (_) => delayDone.future);
      final future = dispatcher.dispatch([
        const ActDelayCommand(Duration(hours: 1)),
      ]);
      dispatcher.cancel();
      await expectLater(future, completes);
      expect(delayDone.isCompleted, isFalse);
    });
  });
}
