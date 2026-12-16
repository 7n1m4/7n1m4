// SPDX-License-Identifier: MIT
//
// Track-A Wave-2 Red->Green regressions:
// - A17b: PcmPlayer generation guard on bare play() / playToEnd()
// - A18:  TurnPacingController deferred-answer release safety &
//         category-aligned filler text resolution

import 'dart:async';
import 'dart:typed_data';

import 'package:anima_control/features/speech/pacing_decisions.dart';
import 'package:anima_control/features/speech/turn_pacing_controller.dart';
import 'package:anima_control/speech/pcm_player.dart';
import 'package:anima_control/speech/pcm_source.dart';
import 'package:audioplayers/audioplayers.dart';
// Transitive platform interface used offline to drive a real AudioPlayer
// without touching platform channels or audio hardware.
// ignore: depend_on_referenced_packages
import 'package:audioplayers_platform_interface/audioplayers_platform_interface.dart';
import 'package:flutter_test/flutter_test.dart';

Uint8List _pcm(int v) => Uint8List.fromList(<int>[v, 0, v, 0]);

Future<void> _pump([int turns = 4]) async {
  for (var i = 0; i < turns; i++) {
    await Future<void>.delayed(Duration.zero);
  }
}

Future<void> _until(bool Function() condition, {int maxTurns = 200}) async {
  for (var i = 0; i < maxTurns; i++) {
    if (condition()) return;
    await Future<void>.delayed(Duration.zero);
  }
  throw StateError('condition not met within $maxTurns turns');
}

class _StubAudioPlayer extends Fake implements AudioPlayer {
  final StreamController<void> completions =
      StreamController<void>.broadcast();
  final StreamController<PlayerState> states =
      StreamController<PlayerState>.broadcast();
  int plays = 0;
  int stops = 0;

  @override
  Stream<PlayerState> get onPlayerStateChanged => states.stream;

  @override
  Stream<void> get onPlayerComplete => completions.stream;

  @override
  Future<void> stop() async {
    stops++;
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
  Future<void> dispose() async {
    await completions.close();
    await states.close();
  }
}

class _QueuedRecorder {
  final List<Uint8List> played = <Uint8List>[];
  final List<Completer<void>> gates = <Completer<void>>[];

  Future<void> play(Uint8List wav) {
    played.add(wav);
    final gate = Completer<void>();
    gates.add(gate);
    return gate.future;
  }
}

class _FakePlayerPlatform extends AudioplayersPlatformInterface {
  final List<Uint8List> playedBytes = <Uint8List>[];
  final StreamController<AudioEvent> events =
      StreamController<AudioEvent>.broadcast();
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
    String playerId,
    ReleaseMode releaseMode,
  ) async {}

  @override
  Future<void> setPlaybackRate(String playerId, double playbackRate) async {}

  @override
  Future<void> setSourceUrl(
    String playerId,
    String url, {
    bool? isLocal,
    String? mimeType,
  }) async {}

  @override
  Future<void> setSourceBytes(
    String playerId,
    Uint8List bytes, {
    String? mimeType,
  }) async {
    await Future<void>.delayed(Duration.zero);
    events.add(
      const AudioEvent(eventType: AudioEventType.prepared, isPrepared: true),
    );
    if (setSourceError != null) throw setSourceError!;
    playedBytes.add(bytes);
  }

  @override
  Future<void> setAudioContext(
    String playerId,
    AudioContext audioContext,
  ) async {}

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
    String playerId,
    String code,
    String message,
  ) async {}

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
    player.positionUpdater = null;
    await player.creatingCompleter.future;
    addTearDown(() async {
      try {
        await player.dispose();
      } on Object {
        // Already disposed by PcmPlayer.dispose.
      }
      AudioplayersPlatformInterface.instance = previousPlayerPlatform;
      GlobalAudioplayersPlatformInterface.instance = previousGlobalPlatform;
      await platform.events.close();
    });
    return _LivePlayer._(platform, player);
  }
}

class _Deadline implements Timer {
  _Deadline(this.atMs, this.callback);

  final int atMs;
  final void Function() callback;

  @override
  bool isActive = true;

  @override
  int tick = 0;

  @override
  void cancel() => isActive = false;

  void fire() {
    isActive = false;
    tick++;
    callback();
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  group('A17b: PcmPlayer generation guard on bare play() / playToEnd()', () {
    test(
      'bare play() preempts active queue, clears pending tail, and unblocks fresh enqueue',
      () async {
        final stub = _StubAudioPlayer();
        final rec = _QueuedRecorder();
        final player = PcmPlayer(player: stub, queuedPlay: rec.play);
        addTearDown(player.dispose);

        player.enqueue(_pcm(1));
        player.enqueue(_pcm(2));
        await _pump();
        expect(rec.played, hasLength(1));
        expect(player.queuedCount, 1);
        expect(player.isQueuePlaying, isTrue);

        await player.play(_pcm(9));
        expect(stub.plays, 1);
        expect(player.queuedCount, 0);
        expect(player.isQueuePlaying, isFalse);

        // Enqueueing a fresh chunk must start immediately, not strand behind
        // the superseded chunk 1.
        player.enqueue(_pcm(3));
        await _pump();
        expect(rec.played, hasLength(2));
        expect(rec.played[1].sublist(44), _pcm(3));
        expect(player.isQueuePlaying, isTrue);

        // Late completion (or error) of superseded chunk 1 must NOT touch the
        // fresh generation or replay dropped chunk 2.
        rec.gates[0].completeError(StateError('stale chunk'));
        await _pump();
        expect(rec.played, hasLength(2));
        expect(player.isQueuePlaying, isTrue);

        rec.gates[1].complete();
        await _pump();
        expect(rec.played, hasLength(2));
        expect(player.queuedCount, 0);
        expect(player.isQueuePlaying, isFalse);
      },
    );

    test(
      'bare playToEnd() preempts active queue and allows fresh enqueue afterwards',
      () async {
        final stub = _StubAudioPlayer();
        final rec = _QueuedRecorder();
        final player = PcmPlayer(player: stub, queuedPlay: rec.play);
        addTearDown(player.dispose);

        player.enqueue(_pcm(11));
        player.enqueue(_pcm(12));
        await _pump();
        expect(rec.played, hasLength(1));
        expect(player.queuedCount, 1);
        expect(player.isQueuePlaying, isTrue);

        final playing = player.playToEnd(_pcm(99), sampleRate: 24000);
        await _until(() => stub.plays == 1);
        expect(player.queuedCount, 0);
        expect(player.isQueuePlaying, isFalse);

        stub.completions.add(null);
        await playing;

        // Stale chunk 11 completing late must not chain dropped chunk 12.
        rec.gates[0].complete();
        await _pump();
        expect(rec.played, hasLength(1));
        expect(player.isQueuePlaying, isFalse);

        // Fresh chunk 13 must start immediately.
        player.enqueue(_pcm(13));
        await _pump();
        expect(rec.played, hasLength(2));
        expect(rec.played[1].sublist(44), _pcm(13));

        rec.gates[1].complete();
        await _pump();
        expect(player.isQueuePlaying, isFalse);
      },
    );

    test(
      'bare play() device failure after enqueue does not strand subsequent enqueue() chunks',
      () async {
        final live = await _LivePlayer.create();
        final player = PcmPlayer(player: live.player);
        addTearDown(player.dispose);

        player.enqueue(_pcm(21));
        await _until(() => live.platform.playedBytes.length == 1);
        player.enqueue(_pcm(22));
        await _pump();
        expect(player.queuedCount, 1);
        expect(player.isQueuePlaying, isTrue);

        // Device fails during bare play(); AudioPlayer never emits completed.
        live.platform.setSourceError = StateError('device busy');
        await player.play(_pcm(90));
        expect(player.queuedCount, 0);
        expect(player.isQueuePlaying, isFalse);

        // Once the device recovers, fresh enqueue() must play instead of
        // stranding behind a stuck _queuePlaying == true flag.
        live.platform.setSourceError = null;
        player.enqueue(_pcm(23));
        await _until(() => live.platform.playedBytes.length == 2);
        expect(live.platform.playedBytes[1].sublist(44), _pcm(23));
      },
    );

    test(
      'bare playToEnd() after enqueue does not replay superseded queued tail on completion',
      () async {
        final live = await _LivePlayer.create();
        final player = PcmPlayer(player: live.player);
        addTearDown(player.dispose);

        player.enqueue(_pcm(31));
        await _until(() => live.platform.playedBytes.length == 1);
        player.enqueue(_pcm(32));
        await _pump();
        expect(player.queuedCount, 1);

        final playing = player.playToEnd(_pcm(95), sampleRate: 24000);
        await _until(() => live.platform.playedBytes.length == 2);
        expect(live.platform.playedBytes[1].sublist(44), _pcm(95));
        expect(player.queuedCount, 0);
        expect(player.isQueuePlaying, isFalse);

        live.platform.emitComplete();
        await playing;
        await _pump();

        // Superseded chunk 32 must never play after playToEnd completes.
        expect(live.platform.playedBytes, hasLength(2));
        expect(player.isQueuePlaying, isFalse);

        // Fresh chunk 33 plays immediately.
        player.enqueue(_pcm(33));
        await _until(() => live.platform.playedBytes.length == 3);
        expect(live.platform.playedBytes[2].sublist(44), _pcm(33));
      },
    );
  });

  group('A18a: TurnPacingController deferred-answer release safety', () {
    test(
      'hung filler playback times out, aborts player, and releases deferred answer',
      () async {
        var now = 0;
        final deadlines = <_Deadline>[];
        final hungGate = Completer<void>();
        final playStarted = Completer<void>();
        AbortHandle? seenAbort;
        var releases = 0;

        final controller = TurnPacingController(
          synthesize: (_) async => (<int>[1, 0], 24000),
          play: (_, _, abort) {
            seenAbort = abort;
            if (!playStarted.isCompleted) playStarted.complete();
            return hungGate.future;
          },
          nowMs: () => now,
          scheduleTimer: (delay, callback) {
            final d = _Deadline(now + delay.inMilliseconds, callback);
            deadlines.add(d);
            return d;
          },
        );
        addTearDown(() {
          if (!hungGate.isCompleted) hungGate.complete();
          controller.dispose();
        });

        controller.startTurn(
          policy: const PacingPolicy(
            enabled: true,
            maxFillersPerTurn: 3,
            pacingIntervalMs: 1000,
            fillers: <ThinkingFiller>[
              ThinkingFiller(text: 'Hmm', enabled: true),
            ],
          ),
          ttft: TtftWindow(),
          providerId: 'test',
          voice: null,
          onAnswerReady: () => releases++,
        );

        final initial = deadlines.singleWhere((t) => t.isActive);
        now = initial.atMs;
        initial.fire();
        await playStarted.future.timeout(const Duration(seconds: 2));
        expect(controller.fillerPlaying, isTrue);
        expect(controller.answerBlockedByFiller, isTrue);

        // Answer arrives and completes while filler playback is hung.
        controller.onAnswer();
        controller.onAssistantEnd();
        await _pump();
        expect(releases, 0);
        expect(controller.answerBlockedByFiller, isTrue);

        // A bounded playback timeout timer must be armed so playback cannot
        // strand the deferred answer forever.
        final activeTimers = deadlines.where((t) => t.isActive).toList();
        expect(activeTimers, hasLength(1));
        now = activeTimers.single.atMs;
        activeTimers.single.fire();
        await _pump();

        expect(seenAbort?.isAborted, isTrue);
        expect(controller.fillerPlaying, isFalse);
        expect(controller.answerBlockedByFiller, isFalse);
        expect(releases, 1);

        // Late error from the timed-out play future must not throw unhandled or
        // fire a second release.
        hungGate.completeError(StateError('late audio failure'));
        await _pump();
        expect(releases, 1);
        expect(deadlines.where((t) => t.isActive), isEmpty);
      },
    );

    test(
      'async playback error with maxFillersPerTurn > 1 settles turn and releases deferred answer',
      () async {
        var now = 0;
        final deadlines = <_Deadline>[];
        var releases = 0;

        final controller = TurnPacingController(
          synthesize: (_) async => (<int>[1, 0], 24000),
          play: (_, _, _) => Future<void>.error(StateError('device error')),
          nowMs: () => now,
          scheduleTimer: (delay, callback) {
            final d = _Deadline(now + delay.inMilliseconds, callback);
            deadlines.add(d);
            return d;
          },
        );
        addTearDown(controller.dispose);

        controller.startTurn(
          policy: const PacingPolicy(
            enabled: true,
            maxFillersPerTurn: 3,
            pacingIntervalMs: 1000,
            fillers: <ThinkingFiller>[
              ThinkingFiller(text: 'Hmm', enabled: true),
            ],
          ),
          ttft: TtftWindow(),
          providerId: 'test',
          voice: null,
          onAnswerReady: () => releases++,
        );

        final initial = deadlines.singleWhere((t) => t.isActive);
        now = initial.atMs;
        initial.fire();
        await _pump();

        expect(controller.fillerPlaying, isFalse);
        expect(controller.answerBlockedByFiller, isFalse);
        expect(releases, 1);
        expect(deadlines.where((t) => t.isActive), isEmpty);
      },
    );

    test(
      'synchronous playback throw settles turn and releases deferred answer',
      () async {
        var now = 0;
        final deadlines = <_Deadline>[];
        var releases = 0;

        final controller = TurnPacingController(
          synthesize: (_) async => (<int>[1, 0], 24000),
          play: (_, _, _) => throw StateError('sync device failure'),
          nowMs: () => now,
          scheduleTimer: (delay, callback) {
            final d = _Deadline(now + delay.inMilliseconds, callback);
            deadlines.add(d);
            return d;
          },
        );
        addTearDown(controller.dispose);

        controller.startTurn(
          policy: const PacingPolicy(
            enabled: true,
            maxFillersPerTurn: 3,
            pacingIntervalMs: 1000,
            fillers: <ThinkingFiller>[
              ThinkingFiller(text: 'Hmm', enabled: true),
            ],
          ),
          ttft: TtftWindow(),
          providerId: 'test',
          voice: null,
          onAnswerReady: () => releases++,
        );

        final initial = deadlines.singleWhere((t) => t.isActive);
        now = initial.atMs;
        initial.fire();
        await _pump();

        expect(controller.fillerPlaying, isFalse);
        expect(controller.answerBlockedByFiller, isFalse);
        expect(releases, 1);
        expect(deadlines.where((t) => t.isActive), isEmpty);
      },
    );

    test(
      'hung pcmFillerPlayer stops PcmPlayer on playback timeout and releases answer',
      () async {
        var now = 0;
        final deadlines = <_Deadline>[];
        var releases = 0;
        final stub = _StubAudioPlayer();
        final player = PcmPlayer(player: stub);
        final controller = TurnPacingController(
          synthesize: (_) async => (<int>[1, 0], 24000),
          play: pcmFillerPlayer(player),
          nowMs: () => now,
          scheduleTimer: (delay, callback) {
            final d = _Deadline(now + delay.inMilliseconds, callback);
            deadlines.add(d);
            return d;
          },
        );
        addTearDown(player.dispose);
        addTearDown(controller.dispose);

        controller.startTurn(
          policy: const PacingPolicy(
            enabled: true,
            maxFillersPerTurn: 2,
            pacingIntervalMs: 1000,
            fillers: <ThinkingFiller>[
              ThinkingFiller(text: 'Hmm', enabled: true),
            ],
          ),
          ttft: TtftWindow(),
          providerId: 'test',
          voice: null,
          onAnswerReady: () => releases++,
        );

        final initial = deadlines.singleWhere((t) => t.isActive);
        now = initial.atMs;
        initial.fire();
        await _until(() => stub.plays == 1);
        expect(controller.fillerPlaying, isTrue);

        controller.onAnswer();
        controller.onAssistantEnd();
        await _pump();
        expect(releases, 0);

        final playbackTimer = deadlines.singleWhere((t) => t.isActive);
        now = playbackTimer.atMs;
        playbackTimer.fire();
        await _pump();

        expect(controller.fillerPlaying, isFalse);
        expect(controller.answerBlockedByFiller, isFalse);
        expect(releases, 1);
      },
    );
  });

  group('A18b: Category-aligned filler text resolution', () {
    test(
      'TurnPacing skips blank category filler and falls back to generic with aligned usedCategories',
      () {
        final ring = TtftWindow()..push(1200);
        const policy = PacingPolicy(
          enabled: true,
          maxFillersPerTurn: 2,
          fillers: <ThinkingFiller>[
            ThinkingFiller(
              text: '   ',
              category: ThinkingFillerCategory.analytical,
              enabled: true,
            ),
            ThinkingFiller(
              text: 'Emotional filler',
              category: ThinkingFillerCategory.emotional,
              enabled: true,
            ),
            ThinkingFiller(
              text: 'Generic fallback',
              category: ThinkingFillerCategory.generic,
              enabled: true,
            ),
          ],
        );
        final turn = TurnPacing(policy, ring, 1000);
        turn.observeReasoning('let me analyze and compute the formula ');
        final due = turn.t0Ms + turn.deadline.afterMs!;
        final sel = turn.armOpportunity(due, Opportunity.initial)!;

        expect(sel.category, ThinkingFillerCategory.generic);
        expect(sel.fillerIndex, 2);
        expect(turn.usedCategories, <ThinkingFillerCategory>[
          ThinkingFillerCategory.generic,
        ]);
      },
    );

    test(
      'TurnPacing skips blank analytical filler to select later non-blank analytical filler',
      () {
        final ring = TtftWindow()..push(1200);
        const policy = PacingPolicy(
          enabled: true,
          maxFillersPerTurn: 2,
          fillers: <ThinkingFiller>[
            ThinkingFiller(
              text: '   ',
              category: ThinkingFillerCategory.analytical,
              enabled: true,
            ),
            ThinkingFiller(
              text: 'Generic fallback',
              category: ThinkingFillerCategory.generic,
              enabled: true,
            ),
            ThinkingFiller(
              text: 'Let me work through the steps.',
              category: ThinkingFillerCategory.analytical,
              enabled: true,
            ),
          ],
        );
        final turn = TurnPacing(policy, ring, 1000);
        turn.observeReasoning('let me analyze and compute the formula ');
        final due = turn.t0Ms + turn.deadline.afterMs!;
        final sel = turn.armOpportunity(due, Opportunity.initial)!;

        expect(sel.category, ThinkingFillerCategory.analytical);
        expect(sel.fillerIndex, 2);
        expect(turn.usedCategories, <ThinkingFillerCategory>[
          ThinkingFillerCategory.analytical,
        ]);
      },
    );

    test(
      'TurnPacingController prefers non-blank generic over non-generic when blank generic precedes other categories',
      () async {
        var now = 0;
        final deadlines = <_Deadline>[];
        final synthTexts = <String>[];

        final controller = TurnPacingController(
          synthesize: (text) async {
            synthTexts.add(text);
            return (<int>[1, 0], 24000);
          },
          play: (_, _, _) async {},
          nowMs: () => now,
          scheduleTimer: (delay, callback) {
            final d = _Deadline(now + delay.inMilliseconds, callback);
            deadlines.add(d);
            return d;
          },
        );
        addTearDown(controller.dispose);

        controller.startTurn(
          policy: const PacingPolicy(
            enabled: true,
            maxFillersPerTurn: 1,
            fillers: <ThinkingFiller>[
              ThinkingFiller(
                text: '   ',
                category: ThinkingFillerCategory.generic,
                enabled: true,
              ),
              ThinkingFiller(
                text: 'Analytical only',
                category: ThinkingFillerCategory.analytical,
                enabled: true,
              ),
              ThinkingFiller(
                text: 'Generic hmm',
                category: ThinkingFillerCategory.generic,
                enabled: true,
              ),
            ],
          ),
          ttft: TtftWindow(),
          providerId: 'test',
          voice: null,
        );

        final initial = deadlines.singleWhere((t) => t.isActive);
        now = initial.atMs;
        initial.fire();
        await _pump();

        expect(synthTexts, <String>['Generic hmm']);
      },
    );

    test(
      'resolveFillerText prefers committed category, then generic, then any enabled filler',
      () {
        const memorySelection = FillerSelection(
          attempt: 1,
          category: ThinkingFillerCategory.memory,
          fillerIndex: 0,
          maxPrepareMs: 3200,
          maxAsideMs: 3200,
        );

        // Blank/mismatched filler at index -> picks later enabled filler in
        // committed category over earlier unrelated category.
        expect(
          resolveFillerText(const <ThinkingFiller>[
            ThinkingFiller(
              text: '   ',
              category: ThinkingFillerCategory.memory,
              enabled: true,
            ),
            ThinkingFiller(
              text: 'Emotional one',
              category: ThinkingFillerCategory.emotional,
              enabled: true,
            ),
            ThinkingFiller(
              text: 'Generic one',
              category: ThinkingFillerCategory.generic,
              enabled: true,
            ),
            ThinkingFiller(
              text: 'Memory recall',
              category: ThinkingFillerCategory.memory,
              enabled: true,
            ),
          ], memorySelection),
          'Memory recall',
        );

        // No enabled filler in committed category -> falls back to generic
        // before any unrelated category.
        expect(
          resolveFillerText(const <ThinkingFiller>[
            ThinkingFiller(
              text: 'Disabled memory',
              category: ThinkingFillerCategory.memory,
              enabled: false,
            ),
            ThinkingFiller(
              text: 'Emotional one',
              category: ThinkingFillerCategory.emotional,
              enabled: true,
            ),
            ThinkingFiller(
              text: 'Generic one',
              category: ThinkingFillerCategory.generic,
              enabled: true,
            ),
          ], memorySelection),
          'Generic one',
        );

        // Neither committed category nor generic enabled -> falls back to any
        // remaining enabled filler.
        expect(
          resolveFillerText(const <ThinkingFiller>[
            ThinkingFiller(
              text: 'Emotional one',
              category: ThinkingFillerCategory.emotional,
              enabled: true,
            ),
          ], memorySelection),
          'Emotional one',
        );
      },
    );

    test(
      'configurable maxPlaybackDuration honors custom timeout and zero disables timer',
      () async {
        var now = 0;
        final deadlines = <_Deadline>[];
        final hungGate = Completer<void>();
        final playStarted = Completer<void>();
        var releases = 0;

        final custom = TurnPacingController(
          synthesize: (_) async => (<int>[1, 0], 24000),
          play: (_, _, _) {
            if (!playStarted.isCompleted) playStarted.complete();
            return hungGate.future;
          },
          nowMs: () => now,
          scheduleTimer: (delay, callback) {
            final d = _Deadline(now + delay.inMilliseconds, callback);
            deadlines.add(d);
            return d;
          },
          maxPlaybackDuration: const Duration(milliseconds: 2500),
        );
        addTearDown(() {
          if (!hungGate.isCompleted) hungGate.complete();
          custom.dispose();
        });

        custom.startTurn(
          policy: const PacingPolicy(
            enabled: true,
            maxFillersPerTurn: 1,
            fillers: <ThinkingFiller>[
              ThinkingFiller(text: 'Hmm', enabled: true),
            ],
          ),
          ttft: TtftWindow(),
          providerId: 'test',
          voice: null,
          onAnswerReady: () => releases++,
        );

        final initial = deadlines.singleWhere((t) => t.isActive);
        now = initial.atMs;
        initial.fire();
        await playStarted.future.timeout(const Duration(seconds: 2));

        final playbackTimer = deadlines.singleWhere((t) => t.isActive);
        expect(playbackTimer.atMs - now, 2500);
        now = playbackTimer.atMs;
        playbackTimer.fire();
        await _pump();
        expect(releases, 1);

        // Zero maxPlaybackDuration skips scheduling a playback timeout timer.
        final unboundedDeadlines = <_Deadline>[];
        final unboundedGate = Completer<void>();
        final unboundedStarted = Completer<void>();
        final unbounded = TurnPacingController(
          synthesize: (_) async => (<int>[1, 0], 24000),
          play: (_, _, _) {
            if (!unboundedStarted.isCompleted) unboundedStarted.complete();
            return unboundedGate.future;
          },
          nowMs: () => now,
          scheduleTimer: (delay, callback) {
            final d = _Deadline(now + delay.inMilliseconds, callback);
            unboundedDeadlines.add(d);
            return d;
          },
          maxPlaybackDuration: Duration.zero,
        );
        addTearDown(() {
          if (!unboundedGate.isCompleted) unboundedGate.complete();
          unbounded.dispose();
        });

        unbounded.startTurn(
          policy: const PacingPolicy(
            enabled: true,
            maxFillersPerTurn: 1,
            fillers: <ThinkingFiller>[
              ThinkingFiller(text: 'Hmm', enabled: true),
            ],
          ),
          ttft: TtftWindow(),
          providerId: 'test',
          voice: null,
        );
        final uInitial = unboundedDeadlines.singleWhere((t) => t.isActive);
        now = uInitial.atMs;
        uInitial.fire();
        await unboundedStarted.future.timeout(const Duration(seconds: 2));
        expect(unboundedDeadlines.where((t) => t.isActive), isEmpty);
        unboundedGate.complete();
        await _pump();
        expect(unbounded.fillerPlaying, isFalse);
      },
    );
  });
}
