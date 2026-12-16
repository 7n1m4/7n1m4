// SPDX-License-Identifier: MIT
//
// W201 TDD: NoopMicInput (lines 42,44,47) — const ctor, empty start stream,
// no-op stop — and MicChunk value defaults. Consumer-visible contract: a
// build without a capture plugin must run, emit no fabricated audio, and
// tolerate stop-before-start / repeated stop / start-after-stop.

import 'dart:async';
import 'dart:typed_data';

import 'package:anima_control/speech/mic_input.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  group('NoopMicInput', () {
    test('const constructor canonicalizes identical instances', () {
      const a = NoopMicInput();
      const b = NoopMicInput();
      expect(identical(a, b), isTrue);
      // Usable through the MicInput abstraction consumers depend on.
      const MicInput input = NoopMicInput();
      expect(input, isA<NoopMicInput>());
    });

    test('start() emits no chunks and completes', () async {
      const input = NoopMicInput();
      final chunks = await input.start().toList();
      expect(chunks, isEmpty);
    });

    test('start() stream is done immediately (no error, single done)', () async {
      const input = NoopMicInput();
      // Stream.empty() may complete without an onDone callback firing on a
      // bare listen; `asFuture` resolving normally is the observable proof
      // the stream completed (done) with no data and no error event.
      final sub = input.start().listen(
        (chunk) => fail('NoopMicInput must not fabricate audio: $chunk'),
        onError: (Object e, StackTrace st) =>
            fail('NoopMicInput stream must not error: $e'),
      );
      await expectLater(sub.asFuture<void>(), completes);
      expect(await input.start().toList(), isEmpty);
    });

    test('stop() before any start completes normally', () async {
      const input = NoopMicInput();
      await expectLater(input.stop(), completes);
    });

    test('stop() is repeatable and start after stop still yields nothing', () async {
      const input = NoopMicInput();
      await input.stop();
      await input.stop();
      expect(await input.start().toList(), isEmpty);
      await input.stop();
    });

    test('multiple independent starts each complete empty', () async {
      const input = NoopMicInput();
      final first = input.start();
      final second = input.start();
      expect(await first.toList(), isEmpty);
      expect(await second.toList(), isEmpty);
    });

    test('consuming start concurrently with stop does not throw or emit', () async {
      const input = NoopMicInput();
      final chunksFuture = input.start().toList();
      await input.stop();
      expect(await chunksFuture, isEmpty);
    });
  });

  group('NoopMicInput amplitude / lifecycle (step 2)', () {
    // MicInput exposes no amplitude/isDone/dispose members: amplitude is
    // derived by consumers from MicChunks (here: RMS of the bytes), and
    // done/stopped state is observable only via stream completion. Assert
    // the concrete consumer-visible values on Noop, plus the same contract
    // on a local tracking fake whose stop/dispose are idempotent.
    double rmsOf(MicChunk c) {
      if (c.pcm16Bytes.isEmpty) return 0;
      var acc = 0.0;
      for (var i = 0; i + 1 < c.pcm16Bytes.length; i += 2) {
        final s = c.pcm16Bytes[i] | (c.pcm16Bytes[i + 1] << 8);
        final v = s > 32767 ? s - 65536 : s;
        acc += v * v;
      }
      return acc == 0 ? 0 : acc / (c.pcm16Bytes.length ~/ 2);
    }

    test('empty stream => zero amplitude frames, total RMS exactly 0.0', () async {
      const input = NoopMicInput();
      final frames = await input.start().map(rmsOf).toList();
      expect(frames, isEmpty);
      expect(frames.fold<double>(0, (a, b) => a + b), 0.0);
    });

    test('done state: stream reports done, second listen also done-empty', () async {
      const input = NoopMicInput();
      final stream = input.start();
      // Stream.empty() is broadcast in Dart; the done-state contract is
      // completion with zero chunks, observable via toList() on both listens.
      expect(await stream.toList(), isEmpty);
      // Fresh start is the documented stopped-state surface: done-empty.
      expect(await input.start().toList(), isEmpty);
    });

    test('stop idempotence: 3 stops + interleaved starts, always empty', () async {
      const input = NoopMicInput();
      for (var i = 0; i < 3; i++) {
        await input.stop();
        expect(await input.start().toList(), isEmpty);
      }
      await input.stop();
    });

    test('local fake: stopped flag, dispose idempotent, closed in tearDown', () async {
      final fake = _TrackingMicInput();
      addTearDown(fake.ensureClosed);
      expect(fake.isDone, isFalse);
      expect(fake.stopCalls, 0);

      final chunks = <MicChunk>[];
      final done = Completer<void>();
      final sub = fake.start().listen(chunks.add, onDone: done.complete);
      addTearDown(sub.cancel);
      fake.emit(MicChunk(pcm16Bytes: Uint8List.fromList([0, 0]), sampleRate: 16000));
      await fake.stop();
      await done.future;
      expect(fake.isDone, isTrue);
      expect(fake.stopCalls, 1);
      expect(chunks, hasLength(1));
      expect(rmsOf(chunks.single), 0.0); // silence => 0 amplitude

      await fake.stop(); // idempotent
      await fake.dispose();
      await fake.dispose(); // idempotent
      expect(fake.isDone, isTrue);
      expect(fake.stopCalls, 1);
      expect(fake.disposeCalls, 1);
    });
  });

  group('MicChunk', () {
    test('defaults channels to 1 and preserves supplied fields', () {
      final bytes = Uint8List.fromList([1, 0, 2, 0]);
      final chunk = MicChunk(pcm16Bytes: bytes, sampleRate: 16000);
      expect(chunk.channels, 1);
      expect(chunk.sampleRate, 16000);
      expect(chunk.pcm16Bytes, same(bytes));
    });

    test('explicit stereo channels and 48kHz preserved, empty PCM allowed', () {
      final chunk =
          MicChunk(pcm16Bytes: Uint8List(0), sampleRate: 48000, channels: 2);
      expect(chunk.channels, 2);
      expect(chunk.sampleRate, 48000);
      expect(chunk.pcm16Bytes, isEmpty);
    });
  });
}

/// Local fake modelling the lifecycle consumers track externally:
/// `isDone` flips on stop/dispose, both are idempotent, controller closed.
class _TrackingMicInput implements MicInput {
  final StreamController<MicChunk> _ctrl = StreamController<MicChunk>();
  bool _done = false;
  int stopCalls = 0;
  int disposeCalls = 0;
  bool get isDone => _done || _ctrl.isClosed;

  void emit(MicChunk c) {
    if (!_ctrl.isClosed) _ctrl.add(c);
  }

  @override
  Stream<MicChunk> start() => _ctrl.stream;

  @override
  Future<void> stop() async {
    if (_done) return;
    stopCalls++;
    _done = true;
    if (!_ctrl.isClosed) await _ctrl.close();
  }

  Future<void> dispose() async {
    if (disposeCalls > 0) return;
    disposeCalls++;
    await stop();
  }

  Future<void> ensureClosed() async {
    if (!_ctrl.isClosed) await _ctrl.close();
  }
}
