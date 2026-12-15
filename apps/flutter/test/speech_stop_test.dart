// SPDX-License-Identifier: MIT

// airi-32xj: a cancelled/error terminal token.delta stops the client-local
// speech queue, including non-final terminals from the daemon publisher.
// Only local handles are aborted: no daemon state writer and no fabricated
// frames. Mirrors the bounded-wait pattern in speech_intent_queue_test.dart.

import 'dart:async';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/main.dart' show speakCompletedTurns;
import 'package:anima_control/speech/pcm_player.dart';
import 'package:anima_control/speech/speech.dart';
import 'package:anima_control/ui/lip_sync_controller.dart';

import 'support/fakes.dart';

class _ControlledPcmSource implements PcmSource {
  _ControlledPcmSource(this._stream);

  final Stream<double> _stream;

  @override
  int get sampleRate => 100;

  @override
  int get channels => 1;

  @override
  Stream<double> open() => _stream;
}

class _ControlledEngine extends TtsEngine {
  _ControlledEngine(this.source);

  final PcmSource source;

  @override
  String get id => 'controlled-stop-test';

  @override
  int get sampleRate => 100;

  @override
  Future<Float32List> synthesize(String text) async => Float32List(0);

  @override
  Future<PcmSource> synthesizeToSource(String text) async => source;

  @override
  void dispose() {}
}

class _CountingPlayer extends PcmPlayer {
  _CountingPlayer() : super(queuedPlay: (_) async {});

  int playCalls = 0;
  int stopCalls = 0;

  @override
  Future<void> play(Uint8List pcm16Bytes, {int sampleRate = 24000}) async {
    playCalls++;
  }

  @override
  Future<void> stop() async {
    stopCalls++;
  }
}

class _GatedFeedController extends LipSyncController {
  _GatedFeedController({required super.actorId, required super.engine});

  final Completer<void> feedStarted = Completer<void>();
  final Completer<void> feedGate = Completer<void>();

  @override
  Future<void> feed(PcmSource source, {AbortHandle? abort}) async {
    if (!feedStarted.isCompleted) feedStarted.complete();
    await feedGate.future;
  }
}

LipSyncController _finiteController() => LipSyncController(
      actorId: 'pet',
      engine: _ControlledEngine(
        _ControlledPcmSource(
          Stream<double>.fromIterable(const [0.5, 0.5]),
        ),
      ),
    );

Future<void> _settle() async {
  for (var i = 0; i < 8; i++) {
    await Future<void>.delayed(Duration.zero);
  }
}

class _Harness {
  _Harness() {
    final listening = Completer<void>();
    samples = StreamController<double>(
      onListen: () {
        if (!listening.isCompleted) listening.complete();
      },
    );
    controller = LipSyncController(
      actorId: 'pet',
      engine: _ControlledEngine(_ControlledPcmSource(samples.stream)),
    );
    frames = <LipSyncRmsData>[];
    controller.frames.listen(frames.add);
    client = FakeChatClient();
    started = Completer<void>();
    gate = Completer<void>();
    queue = SpeechIntentQueue(
      sink: (text, {abort}) async {
        capturedAbort = abort;
        spoken.add(text);
        if (!started.isCompleted) started.complete();
        await gate.future;
        await controller.speak(text, abort: abort);
      },
    );
    speakCompletedTurns(client, controller, queue: queue);
    _listening = listening;
  }

  late final StreamController<double> samples;
  late final LipSyncController controller;
  late final List<LipSyncRmsData> frames;
  late final FakeChatClient client;
  late final Completer<void> started;
  late final Completer<void> gate;
  late final SpeechIntentQueue queue;
  Completer<void>? _listening;
  AbortHandle? capturedAbort;
  final List<String> spoken = <String>[];

  Future<void> startIntent({String text = 'hello', String sessionId = 's1'}) async {
    client.emitEvent(
      tokenDelta(
        delta: text,
        isFinal: true,
        reason: 'complete',
        sessionId: sessionId,
      ),
    );
    await started.future.timeout(const Duration(seconds: 2));
    gate.complete();
    await _listening!.future.timeout(const Duration(seconds: 2));
    for (var i = 0; i < 10; i++) {
      samples.add(1.0);
    }
    await _settle();
    expect(frames, isNotEmpty);
    expect(capturedAbort, isNotNull);
    expect(capturedAbort!.isAborted, isFalse);
  }

  Future<void> expectSilentAfter() async {
    final before = frames.length;
    for (var i = 0; i < 20; i++) {
      samples.add(1.0);
    }
    await _settle();
    expect(frames, hasLength(before));
  }

  void dispose() {
    controller.dispose();
    if (!samples.isClosed) samples.close();
  }
}

Future<void> _waitFor(bool Function() condition) async {
  for (var i = 0; i < 50 && !condition(); i++) {
    await _settle();
  }
}

void main() {
  for (final isFinal in [true, false]) {
    for (final reason in ['cancelled', 'error']) {
      test('$reason terminal (final=$isFinal) aborts the in-flight intent',
          () async {
        final h = _Harness();
        addTearDown(h.dispose);
        await h.startIntent();

        h.client.emitEvent(
          tokenDelta(
            delta: '',
            isFinal: isFinal,
            reason: reason,
            sessionId: 's1',
          ),
        );
        await _settle();

        expect(h.capturedAbort!.isAborted, isTrue);
        await h.expectSilentAfter();
      });
    }
  }

  test('only the active-session terminal advances queued speech', () async {
    final h = _Harness();
    addTearDown(h.dispose);
    await h.startIntent();

    // B is buffered for the bound session while A is still speaking; it
    // must not be flushed (or dropped) by a foreign-session terminal.
    h.client.emitEvent(
      tokenDelta(delta: 'bravo', isFinal: false, sessionId: 's1'),
    );
    h.client.emitEvent(
      tokenDelta(
        delta: '',
        isFinal: true,
        reason: 'complete',
        sessionId: 's2',
      ),
    );
    await _settle();
    expect(h.spoken, ['hello']);
    expect(h.capturedAbort!.isAborted, isFalse);

    // The active session's terminal queues B behind A exactly once.
    h.client.emitEvent(
      tokenDelta(
        delta: '',
        isFinal: true,
        reason: 'complete',
        sessionId: 's1',
      ),
    );
    await _settle();
    expect(h.spoken, ['hello']);

    await h.samples.close();
    for (var i = 0; i < 20 && h.spoken.length < 2; i++) {
      await _settle();
    }
    expect(h.spoken, ['hello', 'bravo']);
  });

  test('a foreign-session cancel cannot stop another session speech', () async {
    final h = _Harness();
    addTearDown(h.dispose);
    await h.startIntent();

    h.client.emitEvent(
      tokenDelta(
        delta: '',
        isFinal: false,
        reason: 'cancelled',
        sessionId: 's2',
      ),
    );
    await _settle();
    expect(h.capturedAbort!.isAborted, isFalse);
    expect(h.spoken, hasLength(1));

    // Let the first intent finish, then a later complete turn for the bound
    // session still speaks (bounded settling, never a real-time sleep).
    await h.samples.close();
    await _settle();
    h.client.emitEvent(
      tokenDelta(
        delta: 'again',
        isFinal: true,
        reason: 'complete',
        sessionId: 's1',
      ),
    );
    for (var i = 0; i < 20 && h.spoken.length < 2; i++) {
      await _settle();
    }
    expect(h.spoken, ['hello', 'again']);
  });

  test('a late previous-session cancel does not stop the rebound session intent', () async {
    final h = _Harness();
    addTearDown(h.dispose);
    final client = FakeChatClient();
    final gates = <String, Completer<void>>{'hello': Completer<void>(), 'world': Completer<void>()};
    final started = <String, Completer<void>>{'hello': Completer<void>(), 'world': Completer<void>()};
    final aborts = <String, AbortHandle>{};
    final spoken = <String>[];
    final local = SpeechIntentQueue(sink: (text, {abort}) async {
      spoken.add(text);
      if (abort != null) aborts[text] = abort;
      if (!started[text]!.isCompleted) started[text]!.complete();
      await gates[text]!.future;
    });
    speakCompletedTurns(client, h.controller, queue: local);
    addTearDown(local.stopAll);

    client.emitEvent(tokenDelta(delta: 'hello', isFinal: true, reason: 'complete', sessionId: 's1'));
    await started['hello']!.future.timeout(const Duration(seconds: 2));
    gates['hello']!.complete();
    await _settle();

    client.emitEvent(tokenDelta(delta: 'world', isFinal: false, sessionId: 's2'));
    client.emitEvent(tokenDelta(delta: '', isFinal: true, reason: 'complete', sessionId: 's2'));
    await started['world']!.future.timeout(const Duration(seconds: 2));
    expect(spoken, ['hello', 'world']);
    expect(aborts['world']!.isAborted, isFalse);

    client.emitEvent(tokenDelta(delta: '', isFinal: true, reason: 'cancelled', sessionId: 's1'));
    await _settle();
    expect(aborts['world']!.isAborted, isFalse);
    expect(spoken, ['hello', 'world']);

    client.emitEvent(tokenDelta(delta: '', isFinal: true, reason: 'cancelled', sessionId: 's2'));
    await _settle();
    expect(aborts['world']!.isAborted, isTrue);

    gates['world']!.complete();
    await _settle();
  });

  test(
    'same-session cancelled partial is dropped and next clean turn speaks',
    () async {
      final controller = LipSyncController(
        actorId: 'pet',
        engine: _ControlledEngine(
          _ControlledPcmSource(const Stream<double>.empty()),
        ),
      );
      addTearDown(controller.dispose);
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final gate = Completer<void>();
      final firstStarted = Completer<void>();
      final nextStarted = Completer<void>();
      final aborts = <AbortHandle?>[];
      final spoken = <String>[];
      final local = SpeechIntentQueue(
        sink: (text, {abort}) async {
          spoken.add(text);
          aborts.add(abort);
          final startedCompleter =
              spoken.length == 1 ? firstStarted : nextStarted;
          if (!startedCompleter.isCompleted) {
            startedCompleter.complete();
          }
          if (spoken.length == 1) {
            await gate.future;
          }
        },
      );
      addTearDown(() {
        if (!gate.isCompleted) gate.complete();
      });
      addTearDown(local.stopAll);
      speakCompletedTurns(client, controller, queue: local);

      client.emitEvent(
        tokenDelta(
          delta: 'hello',
          isFinal: true,
          reason: 'complete',
          sessionId: 's1',
        ),
      );
      await firstStarted.future
          .timeout(const Duration(seconds: 2));
      expect(aborts[0]!.isAborted, isFalse);
      client.emitEvent(
        tokenDelta(
          delta: 'cancelled-frag',
          isFinal: false,
          sessionId: 's1',
        ),
      );
      client.emitEvent(
        tokenDelta(
          delta: '',
          isFinal: false,
          reason: 'cancelled',
          sessionId: 's1',
        ),
      );
      await _settle();
      expect(aborts[0]!.isAborted, isTrue);
      if (!gate.isCompleted) gate.complete();
      await _settle();
      expect(spoken, ['hello']);

      client.emitEvent(
        tokenDelta(
          delta: 'clean',
          isFinal: true,
          reason: 'complete',
          sessionId: 's1',
        ),
      );
      await nextStarted.future
          .timeout(const Duration(seconds: 2));
      expect(spoken, ['hello', 'clean']);
      expect(aborts[1]!.isAborted, isFalse);
      await _settle();
      expect(spoken, ['hello', 'clean']);
    },
  );

  test('cancelled terminal calls player.stop() exactly once', () async {
    final controller = _finiteController();
    addTearDown(controller.dispose);
    final client = FakeChatClient();
    addTearDown(client.dispose);
    final player = _CountingPlayer();
    speakCompletedTurns(client, controller, player: player);

    client.emitEvent(
      tokenDelta(
        delta: 'hello',
        isFinal: true,
        reason: 'complete',
        sessionId: 's1',
      ),
    );
    await _waitFor(() => player.playCalls == 1);
    expect(player.playCalls, 1);

    client.emitEvent(
      tokenDelta(
        delta: '',
        isFinal: true,
        reason: 'cancelled',
        sessionId: 's1',
      ),
    );
    await _settle();
    expect(player.stopCalls, 1);
  });

  test('complete terminal does not stop the player', () async {
    final controller = _finiteController();
    addTearDown(controller.dispose);
    final client = FakeChatClient();
    addTearDown(client.dispose);
    final player = _CountingPlayer();
    speakCompletedTurns(client, controller, player: player);

    client.emitEvent(
      tokenDelta(
        delta: 'hello',
        isFinal: true,
        reason: 'complete',
        sessionId: 's1',
      ),
    );
    await _waitFor(() => player.playCalls == 1);
    await _settle();
    expect(player.playCalls, 1);
    expect(player.stopCalls, 0);
  });

  test('abort during feed prevents player.play()', () async {
    final controller = _GatedFeedController(
      actorId: 'pet',
      engine: _ControlledEngine(
        _ControlledPcmSource(
          Stream<double>.fromIterable(const [0.5, 0.5]),
        ),
      ),
    );
    addTearDown(() {
      if (!controller.feedGate.isCompleted) controller.feedGate.complete();
    });
    addTearDown(controller.dispose);
    final client = FakeChatClient();
    addTearDown(client.dispose);
    final player = _CountingPlayer();
    speakCompletedTurns(client, controller, player: player);

    client.emitEvent(
      tokenDelta(
        delta: 'hello',
        isFinal: true,
        reason: 'complete',
        sessionId: 's1',
      ),
    );
    await controller.feedStarted.future
        .timeout(const Duration(seconds: 2));

    client.emitEvent(
      tokenDelta(
        delta: '',
        isFinal: true,
        reason: 'cancelled',
        sessionId: 's1',
      ),
    );
    await _settle();
    controller.feedGate.complete();
    await _settle();
    expect(player.playCalls, 0);
  });
}
