// SPDX-License-Identifier: MIT
//
// PcmPlayer uncovered-branch sweep (W269): argument validation, the
// injected-player state listener, playToEnd error completion, and the
// best-effort swallow in _run / queued playback.
//
// Two drive paths, both offline and deterministic:
//
// 1. `Fake implements AudioPlayer` stub (same pattern as
//    turn_pacing_controller_test.dart) for tests that only need the
//    player surface the production code calls directly.
// 2. A real `AudioPlayer` backed by a fake platform-interface instance.
//    Its play() awaits an AudioEventType.prepared event followed by a
//    resume, so the fake emits prepared automatically when setSourceBytes
//    runs and exposes `state = PlayerState.completed` to fire the
//    production listener at will.
//
// No Futures are slept on a wall clock: every wait resolves through a
// completer, a stream event, or an event-loop turn.

import 'dart:async';
import 'dart:typed_data';

import 'package:anima_control/speech/pcm_player.dart';
import 'package:audioplayers/audioplayers.dart';
// Transitive platform interface required to fake the lazy AudioPlayer backend
// without altering pubspec.yaml.
// ignore: depend_on_referenced_packages
import 'package:audioplayers_platform_interface/audioplayers_platform_interface.dart';
import 'package:flutter_test/flutter_test.dart';

Uint8List _pcm(int v) => Uint8List.fromList(<int>[v, 0, v, 0]);

Future<void> _pump() => Future<void>.delayed(Duration.zero);

/// Bounded eager wait: fails fast instead of hanging a test when the
/// production chain never fires.
Future<void> _until(bool Function() condition,
    {int maxTurns = 200}) async {
  for (var i = 0; i < maxTurns; i++) {
    if (condition()) return;
    await _pump();
  }
  throw StateError('condition not met within $maxTurns turns');
}

/// Fake platform for a real AudioPlayer: records bytes, auto-emits
/// `prepared` on source set, and lets the test complete a clip.
class _FakePlayerPlatform extends AudioplayersPlatformInterface {
  final List<Uint8List> playedBytes = <Uint8List>[];
  final StreamController<AudioEvent> events =
      StreamController<AudioEvent>.broadcast();
  AudioPlayer? player;
  Object? setSourceError;

  void emitComplete() {
    events.add(const AudioEvent(eventType: AudioEventType.complete));
  }

  @override
  Future<void> create(String playerId) async {}

  @override
  Future<void> dispose(String playerId) async {}

  @override
  Future<void> pause(String playerId) async {}

  @override
  Future<void> stop(String playerId) async {}

  @override
  Future<void> resume(String playerId) async {}

  @override
  Future<void> release(String playerId) async {}

  @override
  Future<void> seek(String playerId, Duration position) async {}

  @override
  Future<void> setBalance(String playerId, double balance) async {}

  @override
  Future<void> setVolume(String playerId, double volume) async {}

  @override
  Future<void> setReleaseMode(
      String playerId, ReleaseMode releaseMode) async {}

  @override
  Future<void> setPlaybackRate(
      String playerId, double playbackRate) async {}

  @override
  Future<void> setSourceUrl(String playerId, String url,
      {bool? isLocal, String? mimeType}) async {}

  @override
  Future<void> setSourceBytes(String playerId, Uint8List bytes,
      {String? mimeType}) async {
    // Emit prepared first: AudioPlayer's Future.wait(setSource, prepared)
    // needs both arms to settle instead of timing out.
    await _pump();
    events.add(const AudioEvent(
        eventType: AudioEventType.prepared, isPrepared: true));
    if (setSourceError != null) throw setSourceError!;
    playedBytes.add(bytes);
  }

  @override
  Future<void> setAudioContext(
      String playerId, AudioContext audioContext) async {}

  @override
  Future<void> setPlayerMode(String playerId, PlayerMode playerMode) async {}

  @override
  Future<int?> getDuration(String playerId) async => null;

  @override
  Future<int?> getCurrentPosition(String playerId) async => null;

  @override
  Future<void> emitLog(String playerId, String message) async {}

  @override
  Future<void> emitError(
      String playerId, String code, String message) async {}

  @override
  Stream<AudioEvent> getEventStream(String playerId) => events.stream;
}

class _FakeGlobalPlatform extends GlobalAudioplayersPlatformInterface {
  @override
  Future<void> init() async {}

  @override
  Future<void> setGlobalAudioContext(AudioContext ctx) async {}

  @override
  Future<void> emitGlobalLog(String message) async {}

  @override
  Future<void> emitGlobalError(String code, String message) async {}

  @override
  Stream<GlobalAudioEvent> getGlobalEventStream() => const Stream.empty();
}

/// Owns the platform swap and a settled real AudioPlayer per test.
class _LivePlayer {
  _LivePlayer._(this.platform, this.player);

  final _FakePlayerPlatform platform;
  final AudioPlayer player;

  static Future<_LivePlayer> create() async {
    final platform = _FakePlayerPlatform();
    final previousPlayerPlatform = AudioplayersPlatformInterface.instance;
    final previousGlobalPlatform = GlobalAudioplayersPlatformInterface.instance;
    AudioplayersPlatformInterface.instance = platform;
    GlobalAudioplayersPlatformInterface.instance = _FakeGlobalPlatform();
    final player = AudioPlayer();
    // No frame-driven position updates: FramePositionUpdater.start() would
    // touch the scheduler binding and throw inside play(), which PcmPlayer
    // then swallows into _queuePlaying=false. Null is safe: AudioPlayer
    // only ever calls it through ?. .
    player.positionUpdater = null;
    platform.player = player;
    await player.creatingCompleter.future;
    addTearDown(() async {
      try {
        await player.dispose();
      } on Object {
        // Already disposed by PcmPlayer.dispose in the test teardown.
      }
      AudioplayersPlatformInterface.instance = previousPlayerPlatform;
      GlobalAudioplayersPlatformInterface.instance = previousGlobalPlatform;
      await platform.events.close();
    });
    return _LivePlayer._(platform, player);
  }
}

/// Stub AudioPlayer for playToEnd error paths that the real player cannot
/// express (a broadcast failure / close on onPlayerComplete).
class _StubPlayer extends Fake implements AudioPlayer {
  _StubPlayer({this.gateStop});

  final StreamController<void> completions =
      StreamController<void>.broadcast();
  final Completer<void>? gateStop;
  int plays = 0;
  int stops = 0;

  @override
  Stream<PlayerState> get onPlayerStateChanged => const Stream.empty();

  @override
  Stream<void> get onPlayerComplete => completions.stream;

  @override
  Future<void> stop() async {
    stops++;
    final gate = gateStop;
    if (gate != null) await gate.future;
  }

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
  }

  @override
  Future<void> dispose() => completions.close();
}

void main() {
  // The lazy AudioPlayer's FramePositionUpdater schedules frame callbacks
  // from play(); a binding must exist or that throw lands in PcmPlayer's
  // best-effort catch and corrupts the queue assertions.
  TestWidgetsFlutterBinding.ensureInitialized();

  group('play validation', () {
    test('non-positive sampleRate throws ArgumentError (line 76)', () {
      final player = PcmPlayer(queuedPlay: (_) async {});
      addTearDown(player.dispose);

      expect(() => player.play(_pcm(1), sampleRate: 0),
          throwsArgumentError);
      expect(() => player.play(_pcm(1), sampleRate: -8000),
          throwsArgumentError);
    });

    test('empty pcm throws ArgumentError (line 79)', () {
      final player = PcmPlayer(queuedPlay: (_) async {});
      addTearDown(player.dispose);

      expect(() => player.play(Uint8List(0)), throwsArgumentError);
      expect(() => player.play(Uint8List(0), sampleRate: 8000),
          throwsArgumentError);
    });

    test('queuedCount and isQueuePlaying start at rest', () {
      final player = PcmPlayer(queuedPlay: (_) async {});
      addTearDown(player.dispose);

      expect(player.queuedCount, 0);
      expect(player.isQueuePlaying, isFalse);
    });
  });

  group('injected player enqueue chain (lines 28-30, 189-194)', () {
    test('completed state advances the queue, other states do not', () async {
      final live = await _LivePlayer.create();
      final player = PcmPlayer(player: live.player);
      addTearDown(player.dispose);

      player.enqueue(_pcm(1));
      await _until(() => live.platform.playedBytes.isNotEmpty);
      expect(live.platform.playedBytes, hasLength(1));
      expect(live.platform.playedBytes.single.sublist(44), _pcm(1));
      expect(player.isQueuePlaying, isTrue);

      player.enqueue(_pcm(2));
      await _pump();
      await _pump();
      expect(live.platform.playedBytes, hasLength(1),
          reason: 'second chunk waits for the completed event');

      live.player.state = PlayerState.playing;
      await _pump();
      await _pump();
      expect(live.platform.playedBytes, hasLength(1),
          reason: 'a non-completed state must not advance the queue');

      live.player.state = PlayerState.completed;
      await _until(() => live.platform.playedBytes.length == 2);
      expect(live.platform.playedBytes[1].sublist(44), _pcm(2));
      expect(player.queuedCount, 0);
      expect(player.isQueuePlaying, isTrue,
          reason: 'still playing the second chunk');

      live.player.state = PlayerState.completed;
      await _until(() => !player.isQueuePlaying);
      expect(live.platform.playedBytes, hasLength(2));
    });

    test('a play failure on the real player drops the chunk without '
        'throwing (lines 195-198, _queuedPlay == null branch)', () async {
      final live = await _LivePlayer.create();
      live.platform.setSourceError = StateError('device gone');
      final player = PcmPlayer(player: live.player);
      addTearDown(player.dispose);

      player.enqueue(_pcm(5));
      expect(player.isQueuePlaying, isTrue);
      await _until(() => !player.isQueuePlaying);
      expect(live.platform.playedBytes, isEmpty);
      expect(player.queuedCount, 0);

      // The queue is usable afterwards: clearing the failure lets the next
      // chunk play normally.
      live.platform.setSourceError = null;
      player.enqueue(_pcm(6));
      await _until(() => live.platform.playedBytes.isNotEmpty);
      expect(live.platform.playedBytes.single.sublist(44), _pcm(6));
      expect(player.isQueuePlaying, isTrue);
    });
  });

  group('_run via play (lines 82, 130-134)', () {
    test('successful play stops then plays the WAV bytes', () async {
      final live = await _LivePlayer.create();
      final player = PcmPlayer(player: live.player);
      addTearDown(player.dispose);

      await player.play(_pcm(3), sampleRate: 16000);
      expect(live.player.state, PlayerState.playing);
      expect(live.platform.playedBytes, hasLength(1));
      final wav = live.platform.playedBytes.single;
      expect(wav.length, 44 + 4);
      expect(String.fromCharCodes(wav.sublist(0, 4)), 'RIFF');
      expect(String.fromCharCodes(wav.sublist(8, 12)), 'WAVE');
      expect(String.fromCharCodes(wav.sublist(36, 40)), 'data');
      final view = ByteData.sublistView(wav);
      expect(view.getUint32(24, Endian.little), 16000);
      expect(view.getUint32(28, Endian.little), 32000);
      expect(view.getUint32(40, Endian.little), 4);
      expect(wav.sublist(44), _pcm(3));
    });

    test('a device failure inside _run is swallowed, never thrown', () async {
      final live = await _LivePlayer.create();
      live.platform.setSourceError = StateError('device gone');
      final player = PcmPlayer(player: live.player);
      addTearDown(player.dispose);

      await player.play(_pcm(4));
      expect(live.platform.playedBytes, isEmpty);
      expect(live.player.state, PlayerState.stopped);
    });
  });

  group('playToEnd onPlayerComplete error (line 106)', () {
    test('error on the complete stream finishes the wait', () async {
      final stub = _StubPlayer();
      final player = PcmPlayer(player: stub);
      addTearDown(player.dispose);
      addTearDown(() => stub.completions.close());

      var returned = false;
      final pending = player
          .playToEnd(_pcm(9), sampleRate: 24000)
          .then((_) => returned = true);
      await _until(() => stub.plays == 1);
      stub.completions.addError(StateError('stream exploded'));
      await pending;
      expect(returned, isTrue);
      expect(stub.plays, 1);
    });

    test('closing the complete stream finishes the wait (onDone)', () async {
      final stub = _StubPlayer();
      final player = PcmPlayer(player: stub);
      addTearDown(player.dispose);

      final pending = player.playToEnd(_pcm(10), sampleRate: 24000);
      await _until(() => stub.plays == 1);
      await stub.completions.close();
      await pending;
      expect(stub.plays, 1);
    });

    test('empty or non-positive input returns without touching the device',
        () async {
      final stub = _StubPlayer();
      final player = PcmPlayer(player: stub);
      addTearDown(player.dispose);
      addTearDown(() => stub.completions.close());

      await player.playToEnd(Uint8List(0), sampleRate: 24000);
      await player.playToEnd(_pcm(1), sampleRate: 0);
      expect(stub.plays, 0);
      expect(stub.stops, 0);
    });

    test('a newer clip superseding a pending playToEnd releases it '
        '(line 100 early return)', () async {
      final gate = Completer<void>();
      final stub = _StubPlayer(gateStop: gate);
      final player = PcmPlayer(player: stub);
      addTearDown(player.dispose);
      addTearDown(() => stub.completions.close());

      final first = player.playToEnd(_pcm(11), sampleRate: 24000);
      await _pump();
      await _pump();
      expect(stub.stops, 1);

      final second = player.playToEnd(_pcm(12), sampleRate: 24000);
      await _pump();
      await _pump();
      expect(stub.stops, 2);

      gate.complete();
      await first;
      await _until(() => stub.plays == 1);
      expect(stub.plays, 1,
          reason: 'the superseded clip never starts; only the newest plays');

      stub.completions.add(null);
      await second;
    });

    test('stop() releases a pending playToEnd via _endClip', () async {
      final stub = _StubPlayer();
      final player = PcmPlayer(player: stub);
      addTearDown(player.dispose);
      addTearDown(() => stub.completions.close());

      final pending = player.playToEnd(_pcm(13), sampleRate: 24000);
      await _until(() => stub.plays == 1);
      await player.stop();
      await pending;
      expect(stub.stops, 2, reason: 'playToEnd stop + explicit stop');
    });

    test('dispose() releases a pending playToEnd via _endClip', () async {
      final stub = _StubPlayer();
      final player = PcmPlayer(player: stub);
      addTearDown(() => stub.completions.close());

      final pending = player.playToEnd(_pcm(14), sampleRate: 24000);
      await _until(() => stub.plays == 1);
      await player.dispose();
      await pending;
      expect(stub.plays, 1);
    });
  });

  group('lazy player listener (lines 44-46)', () {
    test('no-arg PcmPlayer chains queued chunks on platform completion',
        () async {
      // Installing the fake platform is the point; the player PcmPlayer
      // creates lazily is driven purely through platform events.
      final live = await _LivePlayer.create();
      final player = PcmPlayer();
      addTearDown(player.dispose);

      player.enqueue(_pcm(31));
      await _until(() => live.platform.playedBytes.isNotEmpty);
      expect(player.isQueuePlaying, isTrue);

      player.enqueue(_pcm(32));
      await _pump();
      await _pump();
      expect(live.platform.playedBytes, hasLength(1),
          reason: 'second chunk waits for completion');

      live.platform.emitComplete();
      await _until(() => live.platform.playedBytes.length == 2);
      expect(live.platform.playedBytes[1].sublist(44), _pcm(32));

      // A non-completed state event (stop) must not advance the queue or
      // clear the playing flag; only completion does.
      await player.stop();
      await _pump();
      await _pump();
      expect(live.platform.playedBytes, hasLength(2));
      expect(player.isQueuePlaying, isTrue);

      live.platform.emitComplete();
      await _until(() => !player.isQueuePlaying);
      expect(live.platform.playedBytes, hasLength(2));
    });
  });

  group('completeQueuedChunk (line 205)', () {
    test('is a no-op when the queue is empty', () async {
      final played = <Uint8List>[];
      final player = PcmPlayer(queuedPlay: (wav) async {
        played.add(wav);
      });
      addTearDown(player.dispose);

      player.completeQueuedChunk();
      await _pump();
      expect(played, isEmpty);
    });

    test('starts a pending chunk when idle', () async {
      final played = <Uint8List>[];
      final gates = <Completer<void>>[];
      final player = PcmPlayer(queuedPlay: (wav) {
        played.add(wav);
        final c = Completer<void>();
        gates.add(c);
        return c.future;
      });
      addTearDown(player.dispose);

      player.enqueue(_pcm(21));
      player.enqueue(_pcm(22));
      await _pump();
      expect(played, hasLength(1));
      expect(player.isQueuePlaying, isTrue);

      player.completeQueuedChunk();
      await _pump();
      expect(played, hasLength(1),
          reason: 'ignored while a chunk is playing');

      gates[0].complete();
      await _until(() => played.length == 2);
      expect(played[1].sublist(44), _pcm(22));

      gates[1].complete();
      await _until(() => !player.isQueuePlaying);
      expect(player.queuedCount, 0);
    });
  });
}
