// SPDX-License-Identifier: MIT

import 'dart:async';

import 'package:anima_control/features/chat/chat_message_display.dart';
import 'package:anima_control/features/stage/act_marker_parser.dart';
import 'package:anima_control/features/stage/model_expression.dart';
import 'package:anima_control/features/stage/stage_overlay_state.dart';
import 'package:flutter_test/flutter_test.dart';

List<ActStreamToken> parse(String text) => ActMarkerTokenizer().feed(text, isFinal: true);

List<Object?> describe(ActStreamToken token) => switch (token) {
  ActLiteralText() => ['text', token.text],
  ActCueCommand() => ['cue', token.kind, token.tag, token.actorId, token.intensity, token.durationMs],
  ActDelayCommand() => ['delay', token.duration.inMilliseconds],
  ActActorSwitch() => ['actor', token.actorId],
  ActStickerCommand() => ['sticker', token.id, token.surface, token.weight, token.pos],
};

Map<String, dynamic> payload({Object? duration = 3000, Object? session = 'session-b4', int seq = 1}) => {
  'tag': 'happy', 'kind': 'emotion', 'actor_id': 'hero_1', 'intensity': .8,
  'seq': seq, 'ts_ms': 1000, 'duration_ms': duration, 'session_id': session,
};

void main() {
  group('ACT tokenizer', () {
    test('JSON, short, actor, delay and sticker stay in literal order', () {
      final tokens = parse('Hi<|ACTOR:hero_1|><|act {"emotion":{"name":"HAPPY","intensity":0.8,"duration":3},"motion":"Peace_Sign","vfx":"fire","aura":"fire","duration":4}|}<|DELAY:0.5|><|STICKER:{"id":"spark","surface":"both","weight":0.9,"pos":"center"}|>bye');
      expect(tokens.map(describe), [
        ['text', 'Hi'], ['actor', 'hero_1'],
        ['cue', 'emotion', 'happy', 'hero_1', .8, 3000],
        ['cue', 'motion', 'Peace_Sign', 'hero_1', 1.0, 4000],
        ['cue', 'vfx', 'fire', 'hero_1', 1.0, 4000],
        ['delay', 500], ['sticker', 'spark', 'both', .9, 'center'], ['text', 'bye'],
      ]);
    });

    test('every UTF16 boundary keeps marker semantics and surrogate pairs', () {
      const input = '雪😀<|ACTOR:hero_1|><|aCt:emotion="HAPPY",motion:wave,intensity:.8,duration:3|}<|DELAY:50><|STICKER:spark|>café';
      for (var split = 0; split <= input.length; split++) {
        final tokenizer = ActMarkerTokenizer();
        final tokens = [...tokenizer.feed(input.substring(0, split)), ...tokenizer.feed(input.substring(split), isFinal: true)];
        expect(tokens.whereType<ActCueCommand>().map((cue) => cue.tag), ['happy', 'wave'], reason: 'split $split');
        expect(tokens.whereType<ActLiteralText>().map((text) => text.text).join(), '雪😀café');
        for (final literal in tokens.whereType<ActLiteralText>()) {
          expect(literal.text.runes.any((rune) => rune >= 0xd800 && rune <= 0xdfff), isFalse);
        }
        expect(tokens.whereType<ActActorSwitch>().single.actorId, 'hero_1');
        expect(tokens.whereType<ActDelayCommand>().single.duration.inMilliseconds, 50);
      }
    });

    test('brace wrapped JSON and per-object ms take priority', () {
      expect(parse('<|ACT:"emotion":"happy","aura":{"name":"Magic","duration_ms":120},"duration":"4"|>').map(describe), [
        ['cue', 'emotion', 'happy', 'default', 1.0, 4000],
        ['cue', 'vfx', 'Magic', 'default', 1.0, 120],
      ]);
    });

    test('short defaults stay compatible and explicit actor is local', () {
      expect(parse('<|ACTOR:Hero_1><|ACT:emotion=HAPPY,actor=Other,duration=3,duration_ms=10|><|ACT motion:Wave><|ACTOR:bad/id|><|ACT:vfx=fire|>').map(describe), [
        ['actor', 'Hero_1'], ['cue', 'emotion', 'happy', 'other', .7, 10],
        ['cue', 'motion', 'wave', 'Hero_1', .7, null], ['cue', 'vfx', 'fire', 'Hero_1', .7, null],
      ]);
    });

    test('delay units cap and nonpositive handling', () {
      for (final entry in {'0.5': 500, '49': 10000, '50': 50, '10001': 10000, '-1': 0, '0': 0}.entries) {
        expect(parse('<|DELAY:${entry.key}|>').whereType<ActDelayCommand>().single.duration.inMilliseconds, entry.value);
      }
      expect(parse('<|DELAY:NaN|><|DELAY:nope|><|DELAY:Infinity|>'), isEmpty);
    });

    test('sticker defaults, short attributes, valid positions and clamps', () {
      expect(parse('<|STICKER:spark|>').map(describe), [['sticker', 'spark', 'chat', .5, 'random']]);
      expect(parse('<|STICKER:id="spark" surface=stage weight=9 pos=topLeft|>').map(describe), [['sticker', 'spark', 'stage', 1.0, 'topLeft']]);
      expect(parse('<|STICKER:{"id":"x","surface":"wrong","weight":-9,"pos":"wrong"}>').map(describe), [['sticker', 'x', 'chat', .1, 'random']]);
      for (final pos in ['topLeft', 'topRight', 'bottomLeft', 'bottomRight', 'random', 'center']) {
        expect(parse('<|STICKER:id=x,pos=$pos,weight=nope|>').whereType<ActStickerCommand>().single.pos, pos);
      }
      expect(parse('<|STICKER:{}|><|STICKER:id=""|>'), isEmpty);
    });

    test('unfinished final and unknown markers never become spoken text', () {
      final parser = ActMarkerTokenizer();
      expect(parser.feed('hello<|ACT:emotion=happy'), [isA<ActLiteralText>()]);
      expect(parser.finish(), isEmpty);
      expect(parser.feed('new turn', isFinal: true).map(describe), [['text', 'new turn']]);
      expect(parse('a<|unknown:private|>b').whereType<ActLiteralText>().map((t) => t.text).join(), 'ab');
      expect(parse('a < b > c').map(describe), [['text', 'a < b > c']]);
      expect(parse("a<{'|'}ACT:emotion=happy{'|'}>b").map(describe), [
        ['text', 'a'], ['cue', 'emotion', 'happy', 'default', .7, null], ['text', 'b'],
      ]);
    });

    test('bounded complete and partial markers recover without nested injection', () {
      final tokenizer = ActMarkerTokenizer();
      expect(tokenizer.feed('<|ACT:{"emotion":"happy","padding":"${'雪' * 2000}'), isEmpty);
      expect(tokenizer.feed('"}|><|ACT:motion=wave|>', isFinal: true).map(describe), [['cue', 'motion', 'wave', 'default', .7, null]]);
      expect(parse('<|ACT:{"call":{"name":"exec"},"emotion":"bad/tag","motion":"${'a' * 33}"}|>'), isEmpty);
      expect(parse('<|ACT:emotion=happy,emotion=happy,aura=fire,vfx=fire|>').whereType<ActCueCommand>().map((c) => c.tag), ['happy', 'fire']);
    });

    test('quoted delimiters do not cut JSON or execute arbitrary keys', () {
      expect(parse('<|ACT:{"padding":"x > |} y","emotion":"happy","call":"exec"}|>').map(describe), [['cue', 'emotion', 'happy', 'default', 1.0, null]]);
      expect(parse('<|ACT:{"emotion":{"name":"happy","intensity":"NaN","duration":-1},"duration":2}|>').whereType<ActCueCommand>().single.durationMs, 2000);
      expect(parse('<|ACT:emotion=happy,intensity=NaN,duration=90|>').whereType<ActCueCommand>().single.intensity, .7);
      expect(parse('<|ACT:{"emotion":42,"motion":{},"vfx":"bad tag"}|>'), isEmpty);
      expect(parse('<|ACT:emotion=happy,intensity=-1,duration=0|>').map(describe), [['cue', 'emotion', 'happy', 'default', 0.0, 0]]);
    });

    test('final resets sticky actor and reset abandons a partial turn', () {
      final tokenizer = ActMarkerTokenizer();
      tokenizer.feed('<|ACTOR:hero_1|>');
      expect(tokenizer.feed('<|ACT:emotion=happy|>', isFinal: true).whereType<ActCueCommand>().single.actorId, 'hero_1');
      expect(tokenizer.feed('<|ACT:emotion=happy|>', isFinal: true).whereType<ActCueCommand>().single.actorId, 'default');
      tokenizer.feed('<|ACTOR:hero_1|><|ACT:emo');
      tokenizer.reset();
      expect(tokenizer.feed('tion=happy|>', isFinal: true).map(describe), [['text', 'tion=happy|>']]);
    });
  });

  group('ordered action dispatcher', () {
    test('awaits literal playback, pauses, and typed actions in FIFO across batches', () async {
      final log = <String>[];
      final gate = Completer<void>();
      final dispatcher = ActActionDispatcher(
        onText: (text) async { log.add('text:${text.text}'); if (text.text == 'a') await gate.future; },
        onCue: (cue) => log.add('cue:${cue.tag}'),
        onActor: (actor) => log.add('actor:${actor.actorId}'),
        onSticker: (sticker) => log.add('sticker:${sticker.id}'),
        delay: (duration) async => log.add('delay:${duration.inMilliseconds}'),
      );
      final first = dispatcher.dispatch(parse('a<|ACT:emotion=happy|><|DELAY:0.5|>'));
      final second = dispatcher.dispatch(parse('<|ACTOR:hero_1|>b<|STICKER:x|>'));
      await Future<void>.delayed(Duration.zero);
      expect(log, ['text:a']);
      gate.complete();
      await Future.wait([first, second]);
      expect(log, ['text:a', 'cue:happy', 'delay:500', 'actor:hero_1', 'text:b', 'sticker:x']);
    });

    test('cancel releases pending delay and invalidates all queued batches', () async {
      final waiting = Completer<void>();
      final started = Completer<void>();
      final log = <String>[];
      final dispatcher = ActActionDispatcher(
        onText: (text) => log.add(text.text),
        delay: (_) { started.complete(); return waiting.future; },
      );
      final first = dispatcher.dispatch(parse('a<|DELAY:1|>b'));
      final queued = dispatcher.dispatch(parse('old'));
      await started.future;
      dispatcher.cancel();
      await Future.wait([first, queued]);
      expect(log, ['a']);
      await dispatcher.dispatch(parse('new'));
      expect(log, ['a', 'new']);
      waiting.complete();
    });

    test('callback failure reaches caller without poisoning subsequent dispatch', () async {
      final log = <String>[];
      final dispatcher = ActActionDispatcher(onText: (text) {
        if (text.text == 'bad') throw StateError('playback failed');
        log.add(text.text);
      });
      await expectLater(dispatcher.dispatch(parse('bad')), throwsStateError);
      await dispatcher.dispatch(parse('good'));
      expect(log, ['good']);
      await ActActionDispatcher().dispatch(parse('<|ACT:emotion=happy|><|ACTOR:a|><|STICKER:x|>'));
    });
  });

  group('cue lifetime and display', () {
    test('duration and session survive parsing; expiry retains sequence baseline', () {
      final cue = parseExpressionCue(payload())!;
      expect(cue.durationMs, 3000);
      expect(cue.sessionId, 'session-b4');
      final state = StageRenderState(actorId: 'hero_1');
      addTearDown(state.dispose);
      final now = DateTime.utc(2026, 12, 16);
      var notifications = 0;
      state.addListener(() => notifications++);
      expect(state.applyCue(cue, now: now), isTrue);
      expect(state.cueExpiresAt, now.add(const Duration(seconds: 3)));
      expect(state.clearExpired(now.add(const Duration(milliseconds: 2999))), isFalse);
      expect(state.clearExpired(now.add(const Duration(seconds: 3))), isTrue);
      expect(state.cue, isNull);
      expect(state.cueExpiresAt, isNull);
      expect(state.applyCue(cue, now: now), isFalse);
      expect(state.clearExpired(now), isFalse);
      expect(notifications, 2);
    });

    test('missing duration is indefinite and replacing clears previous deadline', () {
      final state = StageRenderState();
      addTearDown(state.dispose);
      final now = DateTime.utc(2026);
      state.applyCue(parseExpressionCue(payload(duration: 0))!, now: now);
      expect(state.clearExpired(now), isTrue);
      state.applyCue(parseExpressionCue(payload(seq: 2))!, now: now);
      state.applyCue(parseExpressionCue(payload(duration: null, session: null, seq: 3))!);
      expect(state.cueExpiresAt, isNull);
      expect(state.clearExpired(now.add(const Duration(days: 1))), isFalse);
      expect(state.cue?.sessionId, isNull);
      state.beginFollowing();
      expect(state.cue, isNull);
      state.applyCue(parseExpressionCue(payload(seq: 4))!, now: now);
      state.clearTransient();
      expect(state.cueExpiresAt, isNull);
    });

    test('invalid optional fields cannot manufacture timers or session identity', () {
      for (final duration in [-1, 1.5, '100', double.nan]) {
        expect(parseExpressionCue(payload(duration: duration)), isNull);
      }
      expect(parseExpressionCue(payload(session: 5)), isNull);
    });

    test('display strips new closing forms without rewriting raw transcript', () {
      const raw = '雪<|ACT:{"emotion":"happy"}|}a<|ACT "motion":"wave">b<|ACTOR:hero_1|}c<|DELAY:0.5|}d<|STICKER:{"id":"x"}|}😀';
      expect(stripMarkers(raw), '雪abcd😀');
      expect(raw, contains('"emotion":"happy"'));
      expect(stripMarkers('a<|ACT:{\n"emotion":"happy"\n}>b'), 'ab');
      expect(stripMarkers('a<|ACT:emotion=happy'), 'a<|ACT:emotion=happy');
    });
  });
}
