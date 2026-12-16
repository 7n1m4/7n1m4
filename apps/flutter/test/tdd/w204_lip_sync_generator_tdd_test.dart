// SPDX-License-Identifier: MIT
import 'dart:async';
import 'dart:math' as math;

import 'package:anima_control/speech/lip_sync_generator.dart';
import 'package:anima_control/speech/pcm_source.dart';
import 'package:flutter_test/flutter_test.dart';

class _ControllerSource implements PcmSource {
  _ControllerSource(this.controller);
  final StreamController<double> controller;
  @override
  int get sampleRate => 1000;
  @override
  int get channels => 1;
  @override
  Stream<double> open() => controller.stream;
}

MemoryPcmSource _mem(List<double> s, {int rate = 1000}) =>
    MemoryPcmSource(sampleRate: rate, channels: 1, samples: s);

void main() {
  group('LipSyncGenerator', () {
    test('maps each full window to stamped frame, suppresses Done', () async {
      var tick = 1000;
      final gen = LipSyncGenerator(
        actorId: 'actor-a',
        source: _mem(List.filled(100, 0.5)),
        abort: AbortHandle(),
        windowMs: 50,
        now: () => DateTime.fromMillisecondsSinceEpoch(tick += 10),
      );
      final frames = await gen.frames().toList();
      expect(frames, hasLength(2));
      expect(frames.map((f) => f.actorId), everyElement('actor-a'));
      expect(frames.map((f) => f.seq), [0, 1]);
      expect(frames.map((f) => f.tsMs), [1010, 1020]);
      expect(frames.map((f) => f.level), everyElement(closeTo(0.5, 1e-9)));
      expect(frames.first.toJson(),
          {'actor_id': 'actor-a', 'level': 0.5, 'seq': 0, 'ts_ms': 1010});
    });

    test('seqOffset starts numbering there', () async {
      final gen = LipSyncGenerator(
        actorId: 'a', source: _mem(List.filled(50, 0.25)),
        abort: AbortHandle(), seqOffset: 42,
        now: () => DateTime.fromMillisecondsSinceEpoch(7),
      );
      final f = await gen.frames().toList();
      expect(f.single.seq, 42);
      expect(f.single.tsMs, 7);
    });

    test('partial tail flush becomes final frame; empty source yields none',
        () async {
      final gen = LipSyncGenerator(
        actorId: 'a', source: _mem(List.filled(70, 0.5)),
        abort: AbortHandle(), windowMs: 50,
        now: () => DateTime.fromMillisecondsSinceEpoch(0),
      );
      expect((await gen.frames().toList()).map((f) => f.level),
          [closeTo(0.5, 1e-9), closeTo(0.5, 1e-9)]);

      final empty = LipSyncGenerator(
        actorId: 'a', source: _mem(const []), abort: AbortHandle(),
        now: () => DateTime.fromMillisecondsSinceEpoch(0),
      );
      expect(await empty.frames().toList(), isEmpty);
    });

    test('level clamping via tap and windowMs respected', () async {
      // 10ms at 1000Hz = 10 samples/window; loud samples clamp to 1.0
      final gen = LipSyncGenerator(
        actorId: 'a', source: _mem(List.filled(20, 2.0)),
        abort: AbortHandle(), windowMs: 10,
        now: () => DateTime.fromMillisecondsSinceEpoch(0),
      );
      final f = await gen.frames().toList();
      expect(f, hasLength(2));
      expect(f.map((x) => x.level), everyElement(1.0));
    });

    test('seq continues across utterances via fresh generator + offset', () async {
      // Documented restart pattern: fresh generator per utterance, seqOffset
      // = next unused seq keeps wire sequence monotonic.
      LipSyncGenerator gen(int offset) => LipSyncGenerator(
            actorId: 'a', source: _mem(List.filled(50, 0.5)),
            abort: AbortHandle(), windowMs: 50, seqOffset: offset,
            now: () => DateTime.fromMillisecondsSinceEpoch(5),
          );
      final first = await gen(0).frames().toList();
      final second = await gen(first.length).frames().toList();
      expect([...first, ...second].map((f) => f.seq), [0, 1]);
    });

    test('restarting the same generator yields fresh frames with monotonic seq',
        () async {
      // Partial-tail source (< 50 samples at 1000Hz / 50ms) exercises the
      // tail-flush path that AmplitudeTap previously suppressed on restart.
      final gen = LipSyncGenerator(
        actorId: 'a',
        source: _mem(List.filled(20, 0.5)),
        abort: AbortHandle(),
        windowMs: 50,
        now: () => DateTime.fromMillisecondsSinceEpoch(5),
      );
      final first = await gen.frames().toList();
      final second = await gen.frames().toList();
      expect(first, hasLength(1));
      expect(second, hasLength(1));
      expect(first.single.seq, 0);
      expect(second.single.seq, 1);
      expect(second.single.level, closeTo(0.5, 1e-9));
    });

    test('aborted before start yields no frames', () async {
      final abort = AbortHandle()..abort();
      final gen = LipSyncGenerator(
        actorId: 'a', source: _mem(List.filled(100, 0.9)),
        abort: abort, windowMs: 50,
        now: () => DateTime.fromMillisecondsSinceEpoch(0),
      );
      expect(await gen.frames().toList(), isEmpty);
    });

    test('abort mid-stream stops further frames and completes', () async {
      final ctrl = StreamController<double>();
      final abort = AbortHandle();
      final gen = LipSyncGenerator(
        actorId: 'a', source: _ControllerSource(ctrl), abort: abort,
        windowMs: 10, // 10 samples per frame at 1000Hz
        now: () => DateTime.fromMillisecondsSinceEpoch(0),
      );
      final collected = <double>[];
      final done = gen.frames().listen((f) => collected.add(f.level));
      addTearDown(() async {
        if (!ctrl.isClosed) await ctrl.close();
        await done.cancel();
      });
      for (var i = 0; i < 10; i++) {
        ctrl.add(0.5);
      }
      await pumpEventQueue();
      expect(collected, hasLength(1));
      abort.abort();
      for (var i = 0; i < 20; i++) {
        ctrl.add(0.9);
      }
      await ctrl.close();
      await pumpEventQueue();
      expect(collected, hasLength(1), reason: 'no post-abort frames');
      expect(collected.single, closeTo(0.5, 1e-9));
    });

    test('default clock stamps plausible epoch ms and windowMs default 50',
        () async {
      final before = DateTime.now().millisecondsSinceEpoch;
      final gen = LipSyncGenerator(
        actorId: 'a', source: _mem(List.filled(50, 0.5)),
        abort: AbortHandle(),
      );
      final f = await gen.frames().toList();
      final after = DateTime.now().millisecondsSinceEpoch;
      expect(gen.windowMs, 50);
      expect(f.single.tsMs, inInclusiveRange(before, after));
    });

    test('fake clock: exact ts sequence, called once per emitted frame', () async {
      final stamps = [1000, 1050, 1200];
      var calls = 0;
      final gen = LipSyncGenerator(
        actorId: 'a', source: _mem(List.filled(150, 0.5)),
        abort: AbortHandle(), windowMs: 50,
        now: () => DateTime.fromMillisecondsSinceEpoch(stamps[calls++]),
      );
      final f = await gen.frames().toList();
      expect(f.map((x) => x.tsMs), stamps);
      expect(calls, 3);
      expect(f.map((x) => x.seq), [0, 1, 2]);
      expect(f.map((x) => x.level), everyElement(closeTo(0.5, 1e-12)));
    });

    test('empty input never consults clock', () async {
      var calls = 0;
      final gen = LipSyncGenerator(
        actorId: 'a', source: _mem(const []), abort: AbortHandle(),
        now: () { calls++; return DateTime.fromMillisecondsSinceEpoch(9); },
      );
      expect(await gen.frames().toList(), isEmpty);
      expect(calls, 0);
    });

    test('silence vs loud: exact RMS, monotonic fake timestamps', () async {
      final samples = <double>[
        ...List.filled(10, 0.0),
        ...List.filled(5, 0.6), ...List.filled(5, -0.8),
        ...List.filled(10, 1.0),
        ...List.filled(5, 0.3),
      ];
      final stamps = [10, 20, 30, 40];
      var i = 0;
      final gen = LipSyncGenerator(
        actorId: 'actor-x', source: _mem(samples), abort: AbortHandle(),
        windowMs: 10,
        now: () => DateTime.fromMillisecondsSinceEpoch(stamps[i++]),
      );
      final f = await gen.frames().toList();
      expect(f.map((x) => x.level), [
        0.0,
        closeTo(math.sqrt(0.5), 1e-12),
        1.0,
        closeTo(0.3, 1e-12),
      ]);
      expect(f.map((x) => x.tsMs), stamps);
      expect(f.map((x) => x.seq), [0, 1, 2, 3]);
      expect(f.map((x) => x.actorId), everyElement('actor-x'));
      for (var k = 1; k < f.length; k++) {
        expect(f[k].tsMs, greaterThan(f[k - 1].tsMs));
      }
    });

    test('constant clock: equal timestamps, seq monotonic', () async {
      final gen = LipSyncGenerator(
        actorId: 'a', source: _mem(List.filled(100, 0.25)),
        abort: AbortHandle(), windowMs: 50,
        now: () => DateTime.fromMillisecondsSinceEpoch(777),
      );
      final f = await gen.frames().toList();
      expect(f.map((x) => x.tsMs), [777, 777]);
      expect(f.map((x) => x.seq), [0, 1]);
      expect(f.map((x) => x.level), everyElement(closeTo(0.25, 1e-12)));
    });

    test('source error propagates to frames listener', () async {
      final ctrl = StreamController<double>();
      final gen = LipSyncGenerator(
        actorId: 'a', source: _ControllerSource(ctrl),
        abort: AbortHandle(), windowMs: 10,
        now: () => DateTime.fromMillisecondsSinceEpoch(0),
      );
      final future = gen.frames().toList();
      addTearDown(ctrl.close);
      ctrl.addError(StateError('boom'));
      await expectLater(future, throwsStateError);
    });
  });
}
