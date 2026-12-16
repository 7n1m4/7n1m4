// SPDX-License-Identifier: MIT
//
// PcmPlayer edge-case sweep (nem_005): generation guard on stop/preempt,
// empty PCM stream handling, double-stop/dispose idempotency, and error
// propagation.
//
// Every path is offline and deterministic: a real `AudioPlayer` backed by a
// fake platform interface drives the lazy-player path, and injected stub
// players drive the queued-play and stop/dispose paths. No wall-clock sleeps.

import 'dart:async';
import 'dart:typed_data';

import 'package:anima_control/speech/pcm_player.dart';
import 'package:audioplayers/audioplayers.dart';
import 'package:flutter_test/flutter_test.dart';

Uint8List _pcm(int v) => Uint8List.fromList(<int>[v, 0, v, 0]);

Future<void> _pump() => Future<void>.delayed(Duration.zero);

/// Bounded eager wait: fails fast instead of hanging a test when the
/// production chain never fires.
Future<void> _until(bool Function() condition, {int maxTurns = 200}) async {
  for (var i = 0; i < maxTurns; i++) {
    if (condition()) return;
    await _pump();
  }
  throw StateError('condition not met within $maxTurns turns');
}

/// Fake platform for a real AudioPlayer: records bytes, auto-emits
/// Stub AudioPlayer for stop/dispose idempotency and playToEnd error paths.
class _StubPlayer extends Fake implements AudioPlayer {
  _StubPlayer();

  final StreamController<void> completions =
      StreamController<void>.broadcast();
  int plays = 0;
  int stops = 0;
  Object? playError;
  bool _disposed = false;

  @override
  Stream<PlayerState> get onPlayerStateChanged => const Stream.empty();

  @override
  Stream<void> get onPlayerComplete => completions.stream;

  @override
  Future<void> stop() async {
    stops++;
  }

  @override
  PlayerState get state => PlayerState.stopped;

  @override
  Future<void> play(
    Source source, {
    double? volume,
    double? balance,
    AudioContext? ctx,
    Duration? position,
    PlayerMode? mode,
  }) async {
    plays++;
    if (playError != null) throw playError!;
  }

  @override
  Future<void> dispose() async {
    if (!_disposed) {
      _disposed = true;
      await completions.close();
    }
  }
}

void main() {
  // The lazy AudioPlayer's FramePositionUpdater schedules frame callbacks
  // from play(); a binding must exist or that throw lands in PcmPlayer's
  // best-effort catch and corrupts the assertions.
  TestWidgetsFlutterBinding.ensureInitialized();

  group('play validation', () {
    test('play rejects empty pcm and non-positive sampleRate', () {
      final player = PcmPlayer(queuedPlay: (_) async {});
      addTearDown(player.dispose);

      expect(() => player.play(Uint8List(0)), throwsArgumentError);
      expect(() => player.play(_pcm(1), sampleRate: 0), throwsArgumentError);
      expect(() => player.play(_pcm(1), sampleRate: -8000),
          throwsArgumentError);
    });
  });

  group('empty stream handling', () {
    test('enqueue drops empty pcm and non-positive sampleRate without '
        'throwing, and plays valid input', () async {
      final played = <Uint8List>[];
      final player = PcmPlayer(queuedPlay: (wav) async {
        played.add(wav);
      });
      addTearDown(player.dispose);

      player.enqueue(Uint8List(0));
      player.enqueue(_pcm(1), sampleRate: 0);
      player.enqueue(_pcm(2));

      await _until(() => played.isNotEmpty);
      expect(played, hasLength(1));
      expect(played.single.sublist(44), _pcm(2));
      expect(player.queuedCount, 0);
    });
  });

  group('stop idempotency', () {
    test('stop is safe before the first play and idempotent', () async {
      final stub = _StubPlayer();
      final player = PcmPlayer(player: stub);
      addTearDown(player.dispose);

      await player.stop(); // before first play
      await player.stop(); // double stop
      await player.stop(); // triple stop
      expect(stub.stops, 3);
    });
  });

  group('dispose idempotency', () {
    test('dispose is idempotent and safe after stop', () async {
      final stub = _StubPlayer();
      final player = PcmPlayer(player: stub);

      await player.stop();
      await player.dispose();
      await player.dispose(); // double dispose
      await player.stop(); // stop after dispose
    });
  });

  group('generation guard on stop/preempt', () {
    test('stopQueue bumps generation and drops a late queued chunk', () async {
      final played = <Uint8List>[];
      final gate = Completer<void>();
      final player = PcmPlayer(queuedPlay: (wav) {
        played.add(wav);
        return gate.future;
      });
      addTearDown(player.dispose);

      player.enqueue(_pcm(1));
      await _until(() => played.isNotEmpty);
      expect(player.isQueuePlaying, isTrue);

      player.enqueue(_pcm(2)); // waits behind chunk 1
      await _pump();
      expect(played, hasLength(1));

      await player.stopQueue(); // preempt: clears queue, bumps generation
      gate.complete(); // chunk 1 resumes; generation changed -> drop chunk 2
      await _pump();
      await _pump();

      expect(played, hasLength(1),
          reason: 'the late chunk 2 was dropped by the generation guard');
      expect(player.isQueuePlaying, isFalse);
      expect(player.queuedCount, 0);
    });
  });

  group('error propagation', () {
    test('device errors during play are swallowed, never propagated', () async {
      final stub = _StubPlayer();
      stub.playError = StateError('device gone');
      final player = PcmPlayer(player: stub);
      addTearDown(player.dispose);

      await player.play(_pcm(4));
      expect(stub.state, PlayerState.stopped);
      expect(stub.plays, 1);

      // playToEnd: a complete-stream error still resolves the future.
      final stub2 = _StubPlayer();
      final p2 = PcmPlayer(player: stub2);
      addTearDown(() => stub2.completions.close());

      final pending = p2.playToEnd(_pcm(9), sampleRate: 24000);
      await _until(() => stub2.plays == 1);
      stub2.completions.addError(StateError('stream exploded'));
      await pending;
      expect(stub2.plays, 1);
    });
  });
}
