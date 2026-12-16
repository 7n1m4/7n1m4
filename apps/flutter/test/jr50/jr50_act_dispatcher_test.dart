// SPDX-License-Identifier: MIT

import 'package:anima_control/features/chat/chat_message_display.dart';
import 'package:anima_control/features/stage/act_marker_parser.dart';
import 'dart:async';

import 'package:flutter_test/flutter_test.dart';

void main() {
  group('ActActionDispatcher FIFO and cancel', () {
    test('executes cue -> delay -> cue in strict FIFO order with instant injected delay', () async {
      final log = <String>[];
      final dispatcher = ActActionDispatcher(
        onCue: (cue) => log.add('cue:${cue.tag}'),
        delay: (_) async {
          log.add('delay');
        },
      );
      await dispatcher.dispatch([
        const ActCueCommand(kind: 'emotion', tag: 'happy'),
        const ActDelayCommand(Duration(seconds: 10)),
        const ActCueCommand(kind: 'emotion', tag: 'sad'),
      ]);
      expect(log, ['cue:happy', 'delay', 'cue:sad']);
    });

    test('cancelling mid-delay prevents subsequent queued actions from firing', () async {
      final waiting = Completer<void>();
      final started = Completer<void>();
      final log = <String>[];
      final dispatcher = ActActionDispatcher(
        onText: (text) => log.add(text.text),
        delay: (_) {
          started.complete();
          return waiting.future;
        },
      );
      final first = dispatcher.dispatch([
        const ActLiteralText('a'),
        const ActDelayCommand(Duration(seconds: 10)),
        const ActLiteralText('b'),
      ]);
      await started.future;
      dispatcher.cancel();
      await first;
      expect(log, ['a']);
      await dispatcher.dispatch([
        const ActLiteralText('new'),
      ]);
      expect(log, ['a', 'new']);
      waiting.complete();
    });
  });

  group('Actor switch and sticker sequencing', () {
    test('actor switch and sticker callbacks fire in sequence between text and cue actions', () async {
      final log = <String>[];
      final dispatcher = ActActionDispatcher(
        onText: (text) => log.add('text:${text.text}'),
        onCue: (cue) => log.add('cue:${cue.tag}'),
        onActor: (actor) => log.add('actor:${actor.actorId}'),
        onSticker: (sticker) => log.add('sticker:${sticker.id}'),
        delay: (_) async {},
      );
      await dispatcher.dispatch([
        const ActLiteralText('Hello'),
        const ActActorSwitch('hero_1'),
        const ActCueCommand(kind: 'emotion', tag: 'happy'),
        const ActStickerCommand(id: 'spark'),
        const ActLiteralText('bye'),
      ]);
      expect(log, [
        'text:Hello',
        'actor:hero_1',
        'cue:happy',
        'sticker:spark',
        'text:bye',
      ]);
    });
  });

  group('stripMarkers display cleaning', () {
    test('strips JSON ACT, short-form ACT, DELAY, ACTOR and STICKER markers cleanly', () {
      expect(
        stripMarkers('Hi<|ACTOR:hero_1|><|act {"emotion":{"name":"HAPPY"}}|><|DELAY:0.5|><|STICKER:{"id":"spark"}|>bye'),
        'Hibye',
      );
    });

    test('empty and plain-text input passes through unchanged', () {
      expect(stripMarkers(''), '');
      expect(stripMarkers('hello world'), 'hello world');
      expect(stripMarkers('Some text, no markers.'), 'Some text, no markers.');
    });

    test('malformed or unclosed marker does not throw', () {
      expect(() => stripMarkers('a<|ACT:emotion=happy'), returnsNormally);
      expect(() => stripMarkers('a<|ACTOR:bad/id|>b'), returnsNormally);
      expect(() => stripMarkers('a <|ACT|> b'), returnsNormally);
      expect(() => stripMarkers('<|ACT:{"broken": json|>'), returnsNormally);
    });
  });
}
