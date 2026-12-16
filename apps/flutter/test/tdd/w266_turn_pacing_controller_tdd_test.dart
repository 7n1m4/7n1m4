// SPDX-License-Identifier: MIT

import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:anima_control/features/speech/pacing_decisions.dart';
import 'package:anima_control/features/speech/turn_pacing_controller.dart';
import 'package:anima_control/speech/pcm_player.dart';
import 'package:anima_control/speech/pcm_source.dart';
import 'package:flutter_test/flutter_test.dart';

/// Fake [Timer] driven by the rig's manual clock.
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

  /// Fires the callback even when cancelled, mirroring a timer callback
  /// already queued at cancellation time; stale-fire tests rely on this.
  void fire() {
    isActive = false;
    tick++;
    callback();
  }
}

/// Rig around the controller's injectable clock/timer seams.
class _Rig {
  _Rig({
    this.synthGate,
    this.synthThrows = false,
    this.synthReturnsNull = false,
    this.playGate,
    this.playThrows = false,
  });

  int now = 0;
  final deadlines = <_Deadline>[];
  final synthTexts = <String>[];
  final played = <(List<int>, int, AbortHandle)>[];
  final playStarted = Completer<void>();
  int releases = 0;

  Completer<(List<int>, int)?>? synthGate;
  bool synthThrows;
  bool synthReturnsNull;
  Completer<void>? playGate;
  bool playThrows;

  late final TurnPacingController controller = TurnPacingController(
    synthesize: _synthesize,
    play: _play,
    nowMs: () => now,
    scheduleTimer: _schedule,
  );

  Timer _schedule(Duration delay, void Function() callback) {
    final deadline = _Deadline(now + delay.inMilliseconds, callback);
    deadlines.add(deadline);
    return deadline;
  }

  Future<(List<int>, int)?> _synthesize(String text) {
    synthTexts.add(text);
    final gate = synthGate;
    if (gate != null) return gate.future;
    if (synthThrows) return Future<(List<int>, int)?>.error(StateError('boom'));
    if (synthReturnsNull) return Future<(List<int>, int)?>.value(null);
    return Future<(List<int>, int)?>.value((<int>[1, 0], 24000));
  }

  Future<void> _play(List<int> pcm16, int sampleRate, AbortHandle abort) {
    played.add((pcm16, sampleRate, abort));
    if (!playStarted.isCompleted) playStarted.complete();
    if (playThrows) return Future<void>.error(StateError('no device'));
    final gate = playGate;
    if (gate != null) return gate.future;
    return Future<void>.value();
  }

  List<_Deadline> get active =>
      deadlines.where((deadline) => deadline.isActive).toList();

  _Deadline activeAt(int atMs) =>
      deadlines.singleWhere((deadline) => deadline.isActive && deadline.atMs == atMs);

  void fireNext() {
    final next = active.reduce((a, b) => a.atMs <= b.atMs ? a : b);
    if (now < next.atMs) now = next.atMs;
    next.fire();
  }

  void fireAt(int atMs) {
    final deadline = activeAt(atMs);
    now = atMs;
    deadline.fire();
  }

  void start({
    PacingPolicy? policy,
    TtftWindow? ttft,
    String? providerId = 'provider',
  }) {
    controller.startTurn(
      policy: policy ?? defaultPolicy(),
      ttft: ttft ?? TtftWindow(),
      providerId: providerId,
      voice: null,
      onAnswerReady: () => releases++,
    );
  }

  Future<void> pump([int rounds = 8]) async {
    for (var i = 0; i < rounds; i++) {
      await Future<void>.delayed(Duration.zero);
    }
  }

  void disposeAll() {
    final synth = synthGate;
    if (synth != null && !synth.isCompleted) synth.complete(null);
    final play = playGate;
    if (play != null && !play.isCompleted) play.complete();
    controller.dispose();
  }
}

PacingPolicy defaultPolicy({
  bool enabled = true,
  double? maxFillersPerTurn = 3,
  double pacingIntervalMs = 1000,
  double? maxFillerSynthesisBudgetMs,
  List<ThinkingFiller>? fillers,
}) {
  return PacingPolicy(
    enabled: enabled,
    maxFillersPerTurn: maxFillersPerTurn,
    pacingIntervalMs: pacingIntervalMs,
    maxFillerSynthesisBudgetMs: maxFillerSynthesisBudgetMs,
    fillers:
        fillers ??
        const <ThinkingFiller>[
          ThinkingFiller(text: 'Hmm', enabled: true),
        ],
  );
}

Map<String, dynamic> cardWithFillers(List<Object?> fillers) {
  return <String, dynamic>{
    'data': <String, dynamic>{
      'extensions': <String, dynamic>{
        'airi': <String, dynamic>{
          'acting': <String, dynamic>{
            'pacing': <String, dynamic>{
              'enabled': true,
              'armMinMs': 900,
              'armMaxMs': 3500,
              'categoryThreshold': 'not-a-number',
              'kFast': 0.25,
              'maxFillersPerTurn': 2,
              'pacingIntervalMs': 1000,
              'maxFillerSynthesisBudgetMs': 1200,
              'maxSynthesisBudgetMs': 2000,
              'fillers': fillers,
            },
          },
        },
      },
    },
  };
}

Uint8List wavBytes({int sampleRate = 8000, List<int> samples = const <int>[0, 16384]}) {
  final data = Uint8List(samples.length * 2);
  final dataView = ByteData.sublistView(data);
  for (var i = 0; i < samples.length; i++) {
    dataView.setInt16(i * 2, samples[i], Endian.little);
  }
  final out = Uint8List(44 + data.length);
  final view = ByteData.sublistView(out);
  void ascii(int offset, String value) {
    for (var i = 0; i < value.length; i++) {
      out[offset + i] = value.codeUnitAt(i);
    }
  }

  ascii(0, 'RIFF');
  view.setUint32(4, out.length - 8, Endian.little);
  ascii(8, 'WAVE');
  ascii(12, 'fmt ');
  view.setUint32(16, 16, Endian.little);
  view.setUint16(20, 1, Endian.little);
  view.setUint16(22, 1, Endian.little);
  view.setUint32(24, sampleRate, Endian.little);
  view.setUint32(28, sampleRate * 2, Endian.little);
  view.setUint16(32, 2, Endian.little);
  view.setUint16(34, 16, Endian.little);
  ascii(36, 'data');
  view.setUint32(40, data.length, Endian.little);
  out.setRange(44, out.length, data);
  return out;
}

class _FakePcmPlayer extends PcmPlayer {
  final gate = Completer<void>();
  final started = Completer<void>();
  int playToEndCalls = 0;
  int stopCalls = 0;
  Uint8List? lastBytes;
  int? lastSampleRate;

  @override
  Future<void> playToEnd(Uint8List pcm16Bytes, {required int sampleRate}) {
    playToEndCalls++;
    lastBytes = pcm16Bytes;
    lastSampleRate = sampleRate;
    if (!started.isCompleted) started.complete();
    return gate.future;
  }

  @override
  Future<void> stop() async {
    stopCalls++;
    if (!gate.isCompleted) gate.complete();
  }
}

void main() {
  group('parsePacingConfig', () {
    test('parses every wire category, trims text, skips malformed entries', () {
      final parsed = parsePacingConfig(
        cardWithFillers(<Object?>[
          42,
          <String, dynamic>{'text': 7},
          <String, dynamic>{'text': '   '},
          <String, dynamic>{
            'text': '  Analytical  ',
            'category': 'analytical',
            'enabled': true,
          },
          <String, dynamic>{
            'text': 'Memory',
            'category': 'memory',
            'enabled': true,
          },
          <String, dynamic>{
            'text': 'Emotional',
            'category': 'emotional',
            'enabled': true,
          },
          <String, dynamic>{
            'text': 'Uncertain',
            'category': 'uncertain',
            'enabled': true,
          },
          <String, dynamic>{
            'text': 'Other',
            'category': 'something-else',
            'enabled': 'yes',
          },
          <String, dynamic>{'text': 'NoCategory', 'enabled': true},
        ]),
        <String, dynamic>{
          'activeProvider': 'provider-1',
          'voice': 'voice-1',
          'activeModel': 'model-1',
        },
      );

      expect(parsed.providerId, 'provider-1');
      expect(parsed.voice, 'voice-1');
      expect(parsed.model, 'model-1');
      expect(parsed.policy.enabled, isTrue);
      expect(parsed.policy.armMinMs, 900.0);
      expect(parsed.policy.armMaxMs, 3500.0);
      expect(parsed.policy.categoryThreshold, isNull);
      expect(parsed.policy.kFast, 0.25);
      expect(parsed.policy.maxFillersPerTurn, 2.0);
      expect(parsed.policy.pacingIntervalMs, 1000.0);
      expect(parsed.policy.maxFillerSynthesisBudgetMs, 1200.0);
      expect(parsed.policy.maxSynthesisBudgetMs, 2000.0);

      final fillers = parsed.policy.fillers!;
      expect(fillers, hasLength(6));
      expect(fillers[0].text, 'Analytical');
      expect(fillers[0].category, ThinkingFillerCategory.analytical);
      expect(fillers[0].enabled, isTrue);
      expect(fillers[1].category, ThinkingFillerCategory.memory);
      expect(fillers[2].category, ThinkingFillerCategory.emotional);
      expect(fillers[3].category, ThinkingFillerCategory.uncertain);
      expect(fillers[4].text, 'Other');
      expect(fillers[4].category, ThinkingFillerCategory.generic);
      expect(fillers[4].enabled, isFalse);
      expect(fillers[5].category, ThinkingFillerCategory.generic);
      expect(fillers[5].enabled, isTrue);
    });

    test('null documents degrade to a disabled, filler-less policy', () {
      final parsed = parsePacingConfig(null, null);

      expect(parsed.policy.enabled, isFalse);
      expect(parsed.policy.fillers, isEmpty);
      expect(parsed.policy.armMinMs, isNull);
      expect(parsed.providerId, isNull);
      expect(parsed.voice, isNull);
      expect(parsed.model, isNull);
    });

    test('direct (unwrapped) document works; empty selections become null', () {
      final doc = cardWithFillers(<Object?>[
        <String, dynamic>{'text': 'Hi', 'enabled': true},
      ])['data']! as Map<String, dynamic>;
      final parsed = parsePacingConfig(doc, <String, dynamic>{
        'activeProvider': '',
        'voice': 42,
        'activeModel': 'model-2',
      });

      expect(parsed.policy.enabled, isTrue);
      expect(parsed.policy.fillers, hasLength(1));
      expect(parsed.providerId, isNull);
      expect(parsed.voice, isNull);
      expect(parsed.model, 'model-2');
    });

    test('non-list fillers are ignored', () {
      final doc = cardWithFillers(<Object?>[])['data']! as Map<String, dynamic>;
      final pacing =
          (doc['extensions'] as Map<String, dynamic>)['airi'] as Map<String, dynamic>;
      final acting = pacing['acting'] as Map<String, dynamic>;
      (acting['pacing'] as Map<String, dynamic>)['fillers'] = 'nope';

      final parsed = parsePacingConfig(doc, null);
      expect(parsed.policy.fillers, isEmpty);
    });
  });

  group('daemonFillerSynthesizer', () {
    test('forwards provider, text, voice and model; decodes raw PCM16', () async {
      String? seenProvider;
      String? seenVoice;
      String? seenModel;
      final synthesizer = daemonFillerSynthesizer(
        ({
          required String providerId,
          required String text,
          String? voice,
          String? model,
        }) async {
          seenProvider = providerId;
          seenVoice = voice;
          seenModel = model;
          expect(text, 'Hmm');
          return <String, dynamic>{
            'audio': base64Encode(Uint8List.fromList(<int>[1, 0, 2, 0])),
          };
        },
        'provider-9',
        'voice-9',
        'model-9',
      );

      final result = await synthesizer('Hmm');
      expect(seenProvider, 'provider-9');
      expect(seenVoice, 'voice-9');
      expect(seenModel, 'model-9');
      expect(result, isNotNull);
      expect(result!.$1, <int>[1, 0, 2, 0]);
      expect(result.$2, 24000);
    });

    test('missing, non-string and empty audio all yield null', () async {
      for (final reply in <Map<String, dynamic>>[
        <String, dynamic>{},
        <String, dynamic>{'audio': 42},
        <String, dynamic>{'audio': ''},
      ]) {
        final synthesizer = daemonFillerSynthesizer(
          ({
            required String providerId,
            required String text,
            String? voice,
            String? model,
          }) async =>
              reply,
          'provider',
          null,
          null,
        );
        expect(await synthesizer('Hmm'), isNull);
      }
    });

    test('WAVE replies are decoded to PCM16 at the file sample rate', () async {
      final wav = wavBytes(samples: <int>[0, 16384, -16384, 32767]);
      final synthesizer = daemonFillerSynthesizer(
        ({
          required String providerId,
          required String text,
          String? voice,
          String? model,
        }) async =>
            <String, dynamic>{'audio': base64Encode(wav)},
        'provider',
        null,
        null,
      );

      final result = await synthesizer('Hmm');
      expect(result, isNotNull);
      expect(result!.$2, 8000);
      expect(result.$1.length, 8);
      final view = ByteData.sublistView(Uint8List.fromList(result.$1));
      expect(view.getInt16(0, Endian.little), 0);
      expect(view.getInt16(2, Endian.little), 16384);
      expect(view.getInt16(4, Endian.little), -16384);
      expect(view.getInt16(6, Endian.little), 32767);
    });
  });

  group('pcmFillerPlayer', () {
    test('already-aborted handle never touches the player', () async {
      final player = _FakePcmPlayer();
      addTearDown(player.dispose);
      final abort = AbortHandle()..abort();

      await pcmFillerPlayer(player)(<int>[1, 0], 24000, abort);
      expect(player.playToEndCalls, 0);
      expect(player.stopCalls, 0);
    });

    test('abort during playback stops the player and ends the future', () async {
      final player = _FakePcmPlayer();
      addTearDown(player.dispose);
      final abort = AbortHandle();
      final bytes = Uint8List.fromList(<int>[1, 0]);

      final playing = pcmFillerPlayer(player)(bytes, 22050, abort);
      await player.started.future.timeout(const Duration(seconds: 2));
      expect(player.lastSampleRate, 22050);
      expect(player.lastBytes, same(bytes));

      abort.abort();
      await playing.timeout(const Duration(seconds: 2));
      expect(player.stopCalls, greaterThanOrEqualTo(1));
    });

    test('plain lists are converted and normal completion never stops', () async {
      final player = _FakePcmPlayer();
      addTearDown(player.dispose);
      final abort = AbortHandle();

      final playing = pcmFillerPlayer(player)(<int>[3, 0], 24000, abort);
      await player.started.future.timeout(const Duration(seconds: 2));
      expect(player.lastBytes, <int>[3, 0]);

      player.gate.complete();
      await playing.timeout(const Duration(seconds: 2));
      expect(player.stopCalls, 0);
    });
  });

  group('TurnPacingController start gates', () {
    test('hasActiveTurn tracks the turn lifecycle', () async {
      final rig = _Rig();
      addTearDown(rig.disposeAll);
      expect(rig.controller.hasActiveTurn, isFalse);

      rig.start();
      expect(rig.controller.hasActiveTurn, isTrue);
      expect(rig.controller.answerBlockedByFiller, isFalse);

      rig.controller.cancelTurn(releaseAnswer: false);
      expect(rig.controller.hasActiveTurn, isFalse);
      await rig.pump();
      expect(rig.releases, 0);
    });

    test('disabled policy, missing provider and filler-less policies gate out', () async {
      final rig = _Rig();
      addTearDown(rig.disposeAll);

      rig.start(policy: defaultPolicy(enabled: false));
      rig.start(providerId: null);
      rig.start(providerId: '');
      rig.start(policy: const PacingPolicy(enabled: true, fillers: null));
      rig.start(policy: defaultPolicy(fillers: const <ThinkingFiller>[]));
      rig.start(
        policy: defaultPolicy(
          fillers: const <ThinkingFiller>[
            ThinkingFiller(text: 'Hmm', enabled: false),
          ],
        ),
      );
      rig.start(
        policy: defaultPolicy(
          fillers: const <ThinkingFiller>[
            ThinkingFiller(text: '   ', enabled: true),
          ],
        ),
      );
      await rig.pump();

      expect(rig.controller.hasActiveTurn, isFalse);
      expect(rig.deadlines, isEmpty);
      expect(rig.synthTexts, isEmpty);
      expect(rig.releases, 0);
    });
  });

  group('TurnPacingController scheduling', () {
    test('ultra-fast provider schedules the first interval, not the initial', () async {
      final rig = _Rig();
      addTearDown(rig.disposeAll);
      final ttft = TtftWindow()..push(100);

      rig.start(ttft: ttft);
      expect(rig.controller.hasActiveTurn, isTrue);
      expect(rig.active, hasLength(1));
      expect(rig.active.single.atMs, 1000);

      rig.fireNext();
      await rig.pump();
      expect(rig.synthTexts, <String>['Hmm']);
      expect(rig.played, hasLength(1));
      expect(rig.played.single.$2, 24000);
    });

    test('refused initial (zero budget, no generic filler) reschedules interval', () async {
      final rig = _Rig();
      addTearDown(rig.disposeAll);
      rig.start(
        policy: defaultPolicy(
          maxFillerSynthesisBudgetMs: 0,
          fillers: const <ThinkingFiller>[
            ThinkingFiller(
              text: 'Analytical only',
              category: ThinkingFillerCategory.analytical,
              enabled: true,
            ),
          ],
        ),
      );

      rig.fireAt(1800);
      await rig.pump();
      // Initial refused by the core; the interval was scheduled instead.
      expect(rig.synthTexts, isEmpty);
      expect(rig.played, isEmpty);
      expect(rig.releases, 0);
      expect(rig.active.single.atMs, 2800);

      rig.fireAt(2800);
      await rig.pump();
      // Interval refused for the same reason: no synthesis ever happens.
      expect(rig.synthTexts, isEmpty);
      expect(rig.played, isEmpty);
      expect(rig.releases, 0);
      expect(rig.controller.hasActiveTurn, isTrue);

      rig.controller.cancelTurn();
      expect(rig.releases, 1);
      expect(rig.controller.hasActiveTurn, isFalse);
    });

    test('stale timer from a superseded turn cannot fire the new turn early', () async {
      final rig = _Rig();
      addTearDown(rig.disposeAll);

      rig.start();
      final stale = rig.active.single;
      rig.start();
      // Superseding releases the previous turn's answer gate exactly once.
      expect(rig.releases, 1);

      stale.fire();
      await rig.pump();
      expect(rig.synthTexts, isEmpty);

      rig.fireAt(1800);
      await rig.pump();
      expect(rig.synthTexts, <String>['Hmm']);
      expect(rig.played, hasLength(1));
    });

    test('timer fired after answer (no longer staging) is ignored', () async {
      final rig = _Rig();
      addTearDown(rig.disposeAll);

      rig.start();
      final initial = rig.active.single;
      rig.controller.onAnswer();
      expect(rig.releases, 0);

      initial.fire();
      await rig.pump();
      expect(rig.synthTexts, isEmpty);
      expect(rig.played, isEmpty);
    });

    test('interval timer fired after settle is ignored', () async {
      final rig = _Rig();
      addTearDown(rig.disposeAll);
      final ttft = TtftWindow()..push(100);

      rig.start(ttft: ttft);
      final interval = rig.active.single;
      rig.controller.onAssistantEnd();
      expect(rig.releases, 0);

      interval.fire();
      await rig.pump();
      expect(rig.synthTexts, isEmpty);
      expect(rig.active, isEmpty);
    });
  });

  group('TurnPacingController filler resolution', () {
    test('falls back to any enabled filler when the selected index is null', () async {
      final rig = _Rig();
      addTearDown(rig.disposeAll);
      rig.start(
        policy: defaultPolicy(
          fillers: const <ThinkingFiller>[
            ThinkingFiller(
              text: '  Analytical filler  ',
              category: ThinkingFillerCategory.analytical,
              enabled: true,
            ),
          ],
        ),
      );

      rig.fireAt(1800);
      await rig.pump();
      expect(rig.synthTexts, <String>['Analytical filler']);
      expect(rig.played, hasLength(1));
      expect(rig.releases, 0);
    });

    test('falls back past a blank filler at the selected index', () async {
      final rig = _Rig();
      addTearDown(rig.disposeAll);
      rig.start(
        policy: defaultPolicy(
          fillers: const <ThinkingFiller>[
            ThinkingFiller(text: '   ', enabled: true),
            ThinkingFiller(
              text: 'Real filler',
              category: ThinkingFillerCategory.analytical,
              enabled: true,
            ),
          ],
        ),
      );

      rig.fireAt(1800);
      await rig.pump();
      expect(rig.synthTexts, <String>['Real filler']);
      expect(rig.played, hasLength(1));
    });

    test('no resolvable filler settles the turn and releases the answer', () async {
      final rig = _Rig();
      addTearDown(rig.disposeAll);
      final fillers = <ThinkingFiller>[
        const ThinkingFiller(text: 'Hmm', enabled: true),
      ];
      rig.start(policy: defaultPolicy(fillers: fillers));
      // The core selects with the default (positive) prepare budget even
      // though no enabled filler remains by fire time.
      fillers[0] = const ThinkingFiller(text: 'Hmm', enabled: false);

      rig.fireAt(1800);
      await rig.pump();
      expect(rig.synthTexts, isEmpty);
      expect(rig.played, isEmpty);
      expect(rig.releases, 1);
      expect(rig.active, isEmpty);
    });
  });

  group('TurnPacingController synthesis budgets', () {
    test('zero prepare budget synthesizes directly and plays', () async {
      final rig = _Rig();
      addTearDown(rig.disposeAll);
      rig.start(policy: defaultPolicy(maxFillerSynthesisBudgetMs: 0));

      rig.fireAt(1800);
      await rig.pump();
      expect(rig.synthTexts, <String>['Hmm']);
      expect(rig.played, hasLength(1));
      expect(rig.releases, 0);
      // No budget timer was ever scheduled for the zero-budget path; the
      // rearmed interval at 2800 is the only pending deadline.
      expect(rig.active.single.atMs, 2800);
    });

    test('zero prepare budget: a throwing synthesizer settles and releases', () async {
      final rig = _Rig(synthThrows: true);
      addTearDown(rig.disposeAll);
      rig.start(policy: defaultPolicy(maxFillerSynthesisBudgetMs: 0));

      rig.fireAt(1800);
      await rig.pump();
      expect(rig.synthTexts, <String>['Hmm']);
      expect(rig.played, isEmpty);
      expect(rig.releases, 1);
    });

    test('zero prepare budget: null audio settles and releases', () async {
      final rig = _Rig(synthReturnsNull: true);
      addTearDown(rig.disposeAll);
      rig.start(policy: defaultPolicy(maxFillerSynthesisBudgetMs: 0));

      rig.fireAt(1800);
      await rig.pump();
      expect(rig.played, isEmpty);
      expect(rig.releases, 1);
    });

    test('budgeted synthesizer that throws settles and releases', () async {
      final rig = _Rig(synthThrows: true);
      addTearDown(rig.disposeAll);
      rig.start();

      rig.fireAt(1800);
      await rig.pump();
      expect(rig.synthTexts, <String>['Hmm']);
      expect(rig.played, isEmpty);
      expect(rig.releases, 1);
      expect(rig.active, isEmpty);
    });

    test('budget timer aborting a slow synthesis settles and releases', () async {
      final gate = Completer<(List<int>, int)?>();
      final rig = _Rig(synthGate: gate);
      addTearDown(rig.disposeAll);
      rig.start();

      rig.fireAt(1800);
      await rig.pump();
      expect(rig.synthTexts, <String>['Hmm']);
      final budget = rig.activeAt(5000);
      expect(budget.isActive, isTrue);

      budget.fire();
      await rig.pump();
      expect(rig.releases, 1);
      expect(rig.played, isEmpty);

      // Late synthesis completion must not revive the settled turn.
      gate.complete((<int>[1, 0], 24000));
      await rig.pump();
      expect(rig.played, isEmpty);
      expect(rig.releases, 1);
    });

    test('synthesis finishing inside the budget cancels the budget timer', () async {
      final gate = Completer<(List<int>, int)?>();
      final rig = _Rig(synthGate: gate);
      addTearDown(rig.disposeAll);
      rig.start();

      rig.fireAt(1800);
      await rig.pump();
      final budget = rig.deadlines.singleWhere((deadline) => deadline.atMs == 5000);

      gate.complete((<int>[7, 0], 16000));
      await rig.pump();
      expect(rig.played, hasLength(1));
      expect(rig.played.single.$1, <int>[7, 0]);
      expect(rig.played.single.$2, 16000);
      expect(budget.isActive, isFalse);
      expect(rig.releases, 0);
    });

    test('failed prepare after cancel does not settle or re-release', () async {
      final gate = Completer<(List<int>, int)?>();
      final rig = _Rig(synthGate: gate);
      addTearDown(rig.disposeAll);
      rig.start();

      rig.fireAt(1800);
      await rig.pump();
      rig.controller.cancelTurn(releaseAnswer: false);
      expect(rig.releases, 0);

      gate.complete(null);
      await rig.pump();
      expect(rig.played, isEmpty);
      expect(rig.releases, 0);
    });
  });

  group('TurnPacingController playback outcomes', () {
    test('a throwing player still disarms and releases at the cap', () async {
      final rig = _Rig(playThrows: true);
      addTearDown(rig.disposeAll);
      rig.start(policy: defaultPolicy(maxFillersPerTurn: 1));

      rig.fireAt(1800);
      await rig.pump();
      expect(rig.played, hasLength(1));
      expect(rig.controller.fillerPlaying, isFalse);
      expect(rig.controller.answerBlockedByFiller, isFalse);
      expect(rig.releases, 1);
      expect(rig.active, isEmpty);
    });

    test('answer during playback is released when the clip ends', () async {
      final playGate = Completer<void>();
      final rig = _Rig(playGate: playGate);
      addTearDown(rig.disposeAll);
      rig.start();

      rig.fireAt(1800);
      await rig.playStarted.future.timeout(const Duration(seconds: 2));
      expect(rig.controller.fillerPlaying, isTrue);

      rig.controller.onAnswer();
      await rig.pump();
      expect(rig.releases, 0);

      playGate.complete();
      await rig.pump();
      expect(rig.controller.fillerPlaying, isFalse);
      expect(rig.releases, 1);
    });
  });

  group('TurnPacingController onAssistantEnd', () {
    test('armed during preparation: aborts, releases, never plays', () async {
      final gate = Completer<(List<int>, int)?>();
      final rig = _Rig(synthGate: gate);
      addTearDown(rig.disposeAll);
      rig.start();

      rig.fireAt(1800);
      await rig.pump();
      expect(rig.synthTexts, <String>['Hmm']);

      rig.controller.onAssistantEnd();
      expect(rig.releases, 1);

      gate.complete((<int>[1, 0], 24000));
      await rig.pump();
      expect(rig.played, isEmpty);
      expect(rig.releases, 1);
      expect(rig.controller.fillerPlaying, isFalse);
    });

    test('while playing: settles silently, release lands at playback end', () async {
      final playGate = Completer<void>();
      final rig = _Rig(playGate: playGate);
      addTearDown(rig.disposeAll);
      rig.start();

      rig.fireAt(1800);
      await rig.playStarted.future.timeout(const Duration(seconds: 2));

      rig.controller.onAssistantEnd();
      await rig.pump();
      expect(rig.releases, 0);
      expect(rig.controller.fillerPlaying, isTrue);

      playGate.complete();
      await rig.pump();
      expect(rig.controller.fillerPlaying, isFalse);
      expect(rig.releases, 1);
    });

    test('with no active turn it is a no-op', () async {
      final rig = _Rig();
      addTearDown(rig.disposeAll);
      rig.controller.onAssistantEnd();
      rig.controller.onAnswer();
      await rig.pump();
      expect(rig.releases, 0);
      expect(rig.controller.hasActiveTurn, isFalse);
    });
  });

  group('TurnPacingController dispose and ttft', () {
    test('dispose during preparation blocks playback and answers', () async {
      final gate = Completer<(List<int>, int)?>();
      final rig = _Rig(synthGate: gate);
      addTearDown(rig.disposeAll);
      rig.start();
      final initial = rig.active.single;

      rig.fireAt(1800);
      await rig.pump();
      rig.controller.dispose();
      expect(rig.controller.hasActiveTurn, isFalse);
      expect(rig.controller.fillerPlaying, isFalse);

      gate.complete((<int>[1, 0], 24000));
      await rig.pump();
      expect(rig.played, isEmpty);
      expect(rig.releases, 0);

      initial.fire();
      await rig.pump();
      expect(rig.synthTexts, <String>['Hmm']);
      expect(rig.played, isEmpty);
    });

    test('dispose during playback swallows the late completion', () async {
      final playGate = Completer<void>();
      final rig = _Rig(playGate: playGate);
      addTearDown(rig.disposeAll);
      rig.start();

      rig.fireAt(1800);
      await rig.playStarted.future.timeout(const Duration(seconds: 2));
      expect(rig.controller.fillerPlaying, isTrue);

      rig.controller.dispose();
      expect(rig.controller.fillerPlaying, isFalse);

      playGate.complete();
      await rig.pump();
      expect(rig.releases, 0);
      expect(rig.active, isEmpty);
      expect(rig.controller.fillerPlaying, isFalse);
    });

    test('recordTtft pushes valid samples and goes inert after cancel', () async {
      final rig = _Rig();
      addTearDown(rig.disposeAll);
      final ttft = TtftWindow();
      rig.start(ttft: ttft);

      rig.controller.recordTtft(600);
      rig.controller.recordTtft(-5);
      rig.controller.recordTtft(double.nan);
      expect(ttft.samples, <double>[600.0]);

      rig.controller.cancelTurn(releaseAnswer: false);
      rig.controller.recordTtft(700);
      expect(ttft.samples, <double>[600.0]);
      expect(ttft.len, 1);
    });
  });
}
