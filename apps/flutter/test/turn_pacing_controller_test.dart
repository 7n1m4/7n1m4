// SPDX-License-Identifier: GPL-3.0-or-later

import 'dart:async';

import 'package:anima_control/features/speech/pacing_decisions.dart';
import 'package:anima_control/features/speech/turn_pacing_controller.dart';
import 'package:anima_control/speech/pcm_player.dart';
import 'package:audioplayers/audioplayers.dart';
import 'package:flutter_test/flutter_test.dart';

class _Device extends Fake implements AudioPlayer {
  final completions = StreamController<void>.broadcast();
  int starts = 0;
  int stops = 0;
  void Function()? onStop;

  @override
  Stream<PlayerState> get onPlayerStateChanged => const Stream.empty();

  @override
  Stream<void> get onPlayerComplete => completions.stream;

  @override
  Future<void> stop() async {
    stops++;
    onStop?.call();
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
    starts++;
  }

  @override
  Future<void> dispose() => completions.close();
}

// Drive only the controller's deadlines. Device completion and subscription
// cleanup run on Dart's real event loop, independently of the pacing clock.
class _Deadline implements Timer {
  _Deadline(this.at, this.callback);

  final int at;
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
  test('answer during second clip waits for device completion', () async {
    var now = 0;
    final deadlines = <_Deadline>[];
    final rearmed = Completer<void>();
    final released = Completer<void>();
    Future<void> advanceToNextClip() async {
      final deadline = deadlines.singleWhere((timer) => timer.isActive);
      now = deadline.at;
      deadline.fire();
      await Future<void>.delayed(Duration.zero);
    }

    final device = _Device();
    final player = PcmPlayer(player: device);
    final controller = TurnPacingController(
      synthesize: (_) async => (<int>[1, 0], 24000),
      play: pcmFillerPlayer(player),
      nowMs: () => now,
      scheduleTimer: (delay, callback) {
        final deadline = _Deadline(now + delay.inMilliseconds, callback);
        deadlines.add(deadline);
        if (delay == const Duration(seconds: 1) && !rearmed.isCompleted) {
          rearmed.complete();
        }
        return deadline;
      },
    );
    addTearDown(player.dispose);
    addTearDown(controller.dispose);
    var releases = 0;
    void start() => controller.startTurn(
      policy: const PacingPolicy(
        enabled: true,
        maxFillersPerTurn: 2,
        pacingIntervalMs: 1000,
        fillers: [
          ThinkingFiller(
            category: ThinkingFillerCategory.generic,
            text: 'Hmm',
            enabled: true,
          ),
        ],
      ),
      ttft: TtftWindow(),
      providerId: 'test',
      voice: null,
      onAnswerReady: () {
        releases++;
        if (!released.isCompleted) released.complete();
      },
    );
    start();
    await advanceToNextClip();
    expect(device.starts, 1);
    expect(controller.answerBlockedByFiller, isTrue);
    device.completions.add(null);
    await rearmed.future.timeout(const Duration(seconds: 2));
    expect(releases, 0);
    expect(controller.answerBlockedByFiller, isFalse);
    final firstEnd = now;
    await advanceToNextClip();
    expect(now - firstEnd, 1000);
    expect(device.starts, 2);
    controller.onAnswer();
    controller.onAssistantEnd();
    await Future<void>.delayed(Duration.zero);
    expect(controller.answerBlockedByFiller, isTrue);
    expect(releases, 0);
    device.completions.add(null);
    await released.future.timeout(const Duration(seconds: 2));
    expect(controller.answerBlockedByFiller, isFalse);
    expect(releases, 1);

    start();
    await advanceToNextClip();
    expect(device.starts, 3);
    final before = device.stops;
    final stopped = Completer<void>();
    device.onStop = stopped.complete;
    controller.cancelTurn(releaseAnswer: false);
    await stopped.future.timeout(const Duration(seconds: 2));
    await Future<void>.delayed(Duration.zero);
    expect(device.stops, before + 1);
    expect(controller.answerBlockedByFiller, isFalse);
    expect(releases, 1);
  });

  test('late clip completion cannot revive cancelled turn', () async {
    var now = 0;
    final deadlines = <_Deadline>[];
    final device = _Device();
    final player = PcmPlayer(player: device);
    final controller = TurnPacingController(
      synthesize: (_) async => (<int>[1, 0], 24000),
      play: pcmFillerPlayer(player),
      nowMs: () => now,
      scheduleTimer: (delay, callback) {
        final deadline = _Deadline(now + delay.inMilliseconds, callback);
        deadlines.add(deadline);
        return deadline;
      },
    );
    addTearDown(player.dispose);
    addTearDown(controller.dispose);
    var releases = 0;
    controller.startTurn(
      policy: const PacingPolicy(
        enabled: true,
        maxFillersPerTurn: 2,
        pacingIntervalMs: 1000,
        fillers: [
          ThinkingFiller(
            category: ThinkingFillerCategory.generic,
            text: 'Hmm',
            enabled: true,
          ),
        ],
      ),
      ttft: TtftWindow(),
      providerId: 'test',
      voice: null,
      onAnswerReady: () => releases++,
    );
    final initial = deadlines.singleWhere((timer) => timer.isActive);
    now = initial.at;
    initial.fire();
    await Future<void>.delayed(Duration.zero);
    expect(device.starts, 1);
    expect(controller.answerBlockedByFiller, isTrue);

    // Cancel while the clip is still pending, then let it complete late.
    controller.cancelTurn(releaseAnswer: false);
    device.completions.add(null);
    await Future<void>.delayed(Duration.zero);
    await Future<void>.delayed(Duration.zero);

    // Late completion must not re-arm, replay, or release the answer.
    expect(device.starts, 1);
    expect(releases, 0);
    expect(controller.answerBlockedByFiller, isFalse);
    expect(deadlines.where((timer) => timer.isActive), isEmpty);
  });

  test('answer during filler preparation aborts before playback', () async {
    var now = 0;
    final deadlines = <_Deadline>[];
    final synthesis = Completer<(List<int>, int)?>();
    final synthesisStarted = Completer<void>();
    final device = _Device();
    final player = PcmPlayer(player: device);
    final controller = TurnPacingController(
      synthesize: (_) {
        if (!synthesisStarted.isCompleted) synthesisStarted.complete();
        return synthesis.future;
      },
      play: pcmFillerPlayer(player),
      nowMs: () => now,
      scheduleTimer: (delay, callback) {
        final deadline = _Deadline(now + delay.inMilliseconds, callback);
        deadlines.add(deadline);
        return deadline;
      },
    );
    addTearDown(player.dispose);
    addTearDown(controller.dispose);
    var releases = 0;
    controller.startTurn(
      policy: const PacingPolicy(
        enabled: true,
        maxFillersPerTurn: 2,
        pacingIntervalMs: 1000,
        fillers: [
          ThinkingFiller(
            category: ThinkingFillerCategory.generic,
            text: 'Hmm',
            enabled: true,
          ),
        ],
      ),
      ttft: TtftWindow(),
      providerId: 'test',
      voice: null,
      onAnswerReady: () => releases++,
    );
    final initial = deadlines.singleWhere((timer) => timer.isActive);
    now = initial.at;
    initial.fire();
    await synthesisStarted.future.timeout(const Duration(seconds: 2));
    expect(device.starts, 0);
    expect(controller.fillerPlaying, isFalse);

    controller.onAnswer();
    expect(releases, 1);

    synthesis.complete((<int>[1, 0], 24000));
    await Future<void>.delayed(Duration.zero);
    await Future<void>.delayed(Duration.zero);
    expect(device.starts, 0);
    expect(releases, 1);
    expect(controller.fillerPlaying, isFalse);
    expect(controller.answerBlockedByFiller, isFalse);
  });

  test('superseded clip completion does not release replacement answer', () async {
    var now = 0;
    final deadlines = <_Deadline>[];
    final gates = <Completer<void>>[];
    final started = List.generate(2, (_) => Completer<void>());
    final newReleased = Completer<void>();

    final controller = TurnPacingController(
      synthesize: (_) async => (<int>[1, 0], 24000),
      play: (_, _, _) {
        final gate = Completer<void>();
        gates.add(gate);
        started[gates.length - 1].complete();
        return gate.future;
      },
      nowMs: () => now,
      scheduleTimer: (delay, callback) {
        final deadline = _Deadline(now + delay.inMilliseconds, callback);
        deadlines.add(deadline);
        return deadline;
      },
    );
    addTearDown(() {
      for (final gate in gates) {
        if (!gate.isCompleted) gate.complete();
      }
      controller.dispose();
    });
    var oldReleases = 0;
    var newReleases = 0;
    const policy = PacingPolicy(
      enabled: true,
      fillers: [
        ThinkingFiller(
          category: ThinkingFillerCategory.generic,
          text: 'Hmm',
          enabled: true,
        ),
      ],
    );
    Future<void> fireInitial(int clip) async {
      final initial = deadlines.singleWhere((timer) => timer.isActive);
      now = initial.at;
      initial.fire();
      await started[clip].future.timeout(const Duration(seconds: 2));
    }

    controller.startTurn(
      policy: policy,
      ttft: TtftWindow(),
      providerId: 'test',
      voice: null,
      onAnswerReady: () => oldReleases++,
    );
    await fireInitial(0);
    expect(gates, hasLength(1));
    expect(controller.answerBlockedByFiller, isTrue);

    // Superseding releases only the old answer gate, then plays the new
    // clip which holds the new answer until its own completion.
    controller.startTurn(
      policy: policy,
      ttft: TtftWindow(),
      providerId: 'test',
      voice: null,
      onAnswerReady: () {
        newReleases++;
        if (!newReleased.isCompleted) newReleased.complete();
      },
    );
    expect(oldReleases, 1);
    expect(newReleases, 0);
    await fireInitial(1);
    expect(gates, hasLength(2));
    expect(controller.answerBlockedByFiller, isTrue);
    controller.onAnswer();
    await Future<void>.delayed(Duration.zero);
    expect(newReleases, 0);
    expect(controller.answerBlockedByFiller, isTrue);

    gates[0].complete();
    await Future<void>.delayed(Duration.zero);
    expect(controller.fillerPlaying, isTrue);
    expect(controller.answerBlockedByFiller, isTrue);
    expect(oldReleases, 1);
    expect(newReleases, 0);

    gates[1].complete();
    await newReleased.future.timeout(const Duration(seconds: 2));
    expect(controller.fillerPlaying, isFalse);
    expect(controller.answerBlockedByFiller, isFalse);
    expect(oldReleases, 1);
    expect(newReleases, 1);
  });
}
